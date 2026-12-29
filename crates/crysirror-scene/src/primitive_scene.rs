// SPDX-License-Identifier: MPL-2.0
//! Bounded primitive scenes for worker-side offscreen capture. Clip space,
//! perspective interpolation and edge ownership use the shared image rasterizer.
use anyhow::{Context, Result, ensure};
use crysirror_image::{
    ImageSurface,
    clip_triangle::{Cull, Vertex, rasterize},
    mip_sampler::bilinear_at,
    rgba_len,
};
use crysirror_puppet::cpu_snapshot::SnapshotTexture;
use glam::{EulerRot, Mat4, Quat, Vec3};
#[derive(Clone, Copy, Debug)]
pub struct Transform {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}
impl Transform {
    pub fn matrix(self) -> Mat4 {
        let [x, y, z] = self.rotation;
        Mat4::from_scale_rotation_translation(
            self.scale.into(),
            Quat::from_euler(EulerRot::XYZ, x, y, z),
            self.position.into(),
        )
    }
}
#[derive(Clone, Copy)]
pub enum Lens {
    Perspective {
        degrees: f32,
        aspect: f32,
    },
    Orthographic {
        left: f32,
        right: f32,
        top: f32,
        bottom: f32,
    },
}
pub struct Camera {
    pub lens: Lens,
    pub transform: Transform,
    pub target: Option<[f32; 3]>,
    pub near: f32,
    pub far: f32,
}
impl Camera {
    pub fn matrix(&self) -> Result<Mat4> {
        let (n, f) = (self.near, self.far);
        ensure!(f > n, "camera depth range");
        let projection = match self.lens {
            Lens::Perspective { degrees, aspect } => {
                ensure!(
                    degrees > 0. && degrees < 180. && aspect > 0. && n > 0.,
                    "camera perspective"
                );
                Mat4::perspective_rh_gl(degrees.to_radians(), aspect, n, f)
            }
            Lens::Orthographic {
                left,
                right,
                top,
                bottom,
            } => {
                ensure!(left != right && top != bottom, "camera bounds");
                Mat4::orthographic_rh_gl(left, right, bottom, top, n, f)
            }
        };
        let view = if let Some(target) = self.target {
            let eye = Vec3::from(self.transform.position);
            let dir = Vec3::from(target) - eye;
            ensure!(
                dir.cross(Vec3::Y).length_squared() > 1e-12,
                "degenerate camera target"
            );
            Mat4::look_at_rh(eye, target.into(), Vec3::Y)
        } else {
            self.transform.matrix().inverse()
        };
        ensure!(
            view.is_finite() && projection.is_finite(),
            "invalid camera transform"
        );
        Ok(projection * view)
    }
}
#[derive(Clone)]
pub enum Shape {
    Mesh(std::sync::Arc<[crate::vertex_animation::Triangle]>),
    Box([f32; 3]),
    Plane([f32; 2]),
    Sphere { radius: f32, segments: [usize; 2] },
}
pub struct Primitive {
    pub shape: Shape,
    pub chain: Vec<Transform>,
    pub color: [u8; 3],
    pub opacity: f32,
    pub lit: bool,
    pub texture: Option<SnapshotTexture>,
}
/// Finite-radius point source in scene coordinates. Intensity falls to
/// zero at the radius and is bounded at the center.
pub struct PointLight {
    pub position: [f32; 3],
    pub color: [u8; 3],
    pub radius: f32,
}

#[derive(Clone, Copy)]
pub struct Fog {
    pub color: [u8; 3],
    pub start: f32,
    pub end: f32,
    /// None uses linear interpolation between start and end.
    pub density: Option<f32>,
}

#[derive(Default)]
pub struct SurfaceEffect {
    /// RGBA modulation at v=0 and v=1, interpolated over texture space.
    pub gradient: Option<[[u8; 4]; 2]>,
    pub fog: Option<Fog>,
}

#[derive(Default)]
pub struct Environment {
    pub points: Vec<PointLight>,
    /// World-space half spaces, retaining points where dot(plane, [p,1]) >= 0.
    pub planes: Vec<[f32; 4]>,
    /// Surface effects in object order. Missing entries are unmodified.
    pub effects: Vec<SurfaceEffect>,
}

impl Environment {
    /// Clip a world-space line against user planes and the homogeneous
    /// frustum before dividing by W. Coordinates are returned in NDC.
    pub fn project_segment(&self, vp: Mat4, [a,b]:[Vec3;2])->Option<[[f32;2];2]> {
        let (a,b)=(a.extend(1.),b.extend(1.));
        let (p,q)=(vp*a,vp*b);
        if !p.is_finite() || !q.is_finite(){return None}
        let mut start=0f32;
        let mut end=1f32;
        let mut clip=|x:f32,y:f32|{
            if x<0. && y<0. {return false}
            if x<0. {start=start.max(x/(x-y))}
            if y<0. {end=end.min(x/(x-y))}
            start<=end
        };
        for &plane in &self.planes {
            let n=glam::Vec4::from(plane);
            if !clip(n.dot(a),n.dot(b)){return None}
        }
        for k in 0..3 {
            if !clip(p.w-p[k],q.w-q[k]) || !clip(p.w+p[k],q.w+q[k]){return None}
        }
        if !clip(p.w-1e-6,q.w-1e-6){return None}
        Some([start,end].map(|t|{
            let v=p.lerp(q,t);
            [v.x/v.w,v.y/v.w]
        }))
    }
}

#[derive(Clone, Copy)]
pub struct Light {
    pub direction: Option<[f32; 3]>,
    pub color: [u8; 3],
    pub intensity: f32,
}
pub struct Scene {
    pub camera: Camera,
    pub lights: Vec<Light>,
    pub objects: Vec<Primitive>,
    pub clear: [u8; 4],
}
type Corner = (Vec3, [f32; 2]);
fn triangles(shape: Shape, mut emit: impl FnMut([Corner; 3]) -> Result<()>) -> Result<()> {
    match shape {
        Shape::Mesh(faces) => {
            for face in faces.iter() {
                emit(face.map(|(p,uv)| (Vec3::from(p),uv)))?;
            }
        }
        Shape::Sphere {
            radius,
            segments: [nx, ny],
        } => {
            ensure!(
                (3..=128).contains(&nx) && (2..=128).contains(&ny) && radius > 0.,
                "sphere geometry"
            );
            let point = |i: usize, j: usize| {
                let u = i as f32 / nx as f32;
                let v = j as f32 / ny as f32;
                let (s, c) = (std::f32::consts::TAU * u).sin_cos();
                let (t, z) = (std::f32::consts::PI * v).sin_cos();
                (Vec3::new(-c * t, z, s * t) * radius, [u, v])
            };
            for j in 0..ny {
                for i in 0..nx {
                    let q = [
                        point(i, j),
                        point(i + 1, j),
                        point(i + 1, j + 1),
                        point(i, j + 1),
                    ];
                    emit([q[0], q[2], q[1]])?;
                    emit([q[0], q[3], q[2]])?;
                }
            }
        }
        _ => {
            let (extent, count) = match shape {
                Shape::Plane([w, h]) => (Vec3::new(w, h, 0.), 1),
                Shape::Box(s) => (Vec3::from(s), 6),
                _ => unreachable!(),
            };
            ensure!(
                extent.is_finite() && extent.min_element() >= 0.,
                "geometry extent"
            );
            for (normal, x, y) in [
                (Vec3::Z, Vec3::X, Vec3::Y),
                (-Vec3::Z, -Vec3::X, Vec3::Y),
                (Vec3::X, -Vec3::Z, Vec3::Y),
                (-Vec3::X, Vec3::Z, Vec3::Y),
                (Vec3::Y, Vec3::X, -Vec3::Z),
                (-Vec3::Y, Vec3::X, Vec3::Z),
            ]
            .into_iter()
            .take(count)
            {
                let q = [[0f32, 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[u, v]| {
                    (
                        (normal + x * (2. * u - 1.) + y * (1. - 2. * v)) * extent * 0.5,
                        [u, v],
                    )
                });
                emit([q[0], q[2], q[1]])?;
                emit([q[0], q[3], q[2]])?;
            }
        }
    }
    Ok(())
}
/// Collision geometry in the same coordinate frame as primitive capture.
/// Bounding boxes are constructed in local space before applying the chain.
impl Shape {
    pub fn collision_triangles(&self,chain:&[Transform],bounds_only:bool)->Result<Vec<[[f32;3];3]>> {
        ensure!(chain.len()<=64,"transform depth");
        let matrix=chain.iter().fold(Mat4::IDENTITY,|m,t|m*t.matrix());
        ensure!(matrix.is_finite(),"invalid collision transform");
        let mut center=Vec3::ZERO;
        let shape=if bounds_only{
            let (mut min,mut max)=(Vec3::splat(f32::INFINITY),Vec3::splat(f32::NEG_INFINITY));
            triangles(self.clone(),|face|{
                for (v,_) in face {min=min.min(v);max=max.max(v)}
                Ok(())
            })?;
            center=(min+max)*0.5;
            Self::Box((max-min).to_array())
        }else{self.clone()};
        let mut out=Vec::new();
        triangles(shape,|face|{
            ensure!(out.len()<262144,"collision triangle limit");
            out.push(face.map(|(p,_)|matrix.transform_point3(p+center).to_array()));
            Ok(())
        })?;
        Ok(out)
    }
}
/// Additional shading inputs for offscreen primitive captures.
#[derive(Clone, Copy, Default)]
pub struct Material {
    pub shading: Shading,
    pub emissive: [u8; 3],
    pub flat: bool,
    /// Zero selects filled triangles, positive values are line widths in pixels.
    pub wireframe: f32,
}

#[derive(Clone, Copy, Default)]
pub enum Shading {
    #[default]
    Diffuse,
    Phong {
        specular: [u8; 3],
        shininess: f32,
    },
    Standard {
        roughness: f32,
        metalness: f32,
    },
}

fn rgb(c: [u8; 3]) -> Vec3 {
    Vec3::from(c.map(|n| n as f32 / 255.))
}

impl Material {
    fn shade(self, lights: impl IntoIterator<Item=Light>, base: Vec3, n: Vec3, v: Vec3) -> Vec3 {
        let mut out = rgb(self.emissive);
        for l in lights {
            let radiance = rgb(l.color) * l.intensity.max(0.);
            let Some(dir) = l.direction else {
                let kd = match self.shading {
                    Shading::Standard { metalness, .. } => 1. - metalness.clamp(0., 1.),
                    _ => 1.,
                };
                out += base * radiance * kd;
                continue;
            };
            let incoming = Vec3::from(dir).normalize_or_zero();
            let nl = n.dot(incoming).clamp(0., 1.);
            if nl <= 0. {
                continue;
            }
            let halfway = (incoming + v).normalize_or_zero();
            let nh = n.dot(halfway).clamp(0., 1.);
            let response = match self.shading {
                Shading::Diffuse => base,
                Shading::Phong {
                    specular,
                    shininess,
                } => base + rgb(specular) * nh.powf(shininess.max(0.001)),
                Shading::Standard {
                    roughness,
                    metalness,
                } => {
                    // CPU equivalent of the shared pbr.wgsl direct GGX lobe.
                    let a2 = roughness.clamp(0.045, 1.).powi(4);
                    let metal = metalness.clamp(0., 1.);
                    let nv = n.dot(v).clamp(0., 1.);
                    let f0 = Vec3::splat(0.04).lerp(base, metal);
                    let f = f0 + (Vec3::ONE - f0) * (1. - v.dot(halfway).clamp(0., 1.)).powi(5);
                    let d = a2 / (std::f32::consts::PI * (nh * nh * (a2 - 1.) + 1.).powi(2));
                    let gv = nl * (nv * nv * (1. - a2) + a2).sqrt();
                    let gl = nv * (nl * nl * (1. - a2) + a2).sqrt();
                    let visibility = 0.5 / (gv + gl).max(1e-5);
                    (Vec3::ONE - f) * base * ((1. - metal) / std::f32::consts::PI)
                        + f * d * visibility
                }
            };
            out += radiance * response * nl;
        }
        out
    }
}

impl Scene {
    pub fn render(&self, [w, h]: [u32; 2], check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        self.render_with_materials([w, h], &[], check)
    }

    /// Materials match objects by index. An empty slice retains the default diffuse model.
    pub fn render_with_materials(
        &self,
        [w, h]: [u32; 2],
        materials: &[Material],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<ImageSurface> {
        self.render_projected([w,h],materials,self.camera.matrix()?,check)
    }

    /// Use an explicit world-to-clip matrix for custom projections. Eye and
    /// lens state still control the view-dependent material calculations.
    pub fn render_projected(
        &self,
        [w,h]:[u32;2],
        materials:&[Material],
        vp:Mat4,
        check:&dyn Fn()->Result<()>,
    )->Result<ImageSurface>{
        self.render_environment([w,h],materials,Some(vp),&Environment::default(),check)
    }

    /// Project with optional custom view-projection and bounded lighting,
    /// clipping and per-surface effects. Depth is shared by the entire draw.
    pub fn render_environment(
        &self,
        [w,h]:[u32;2],
        materials:&[Material],
        projection:Option<Mat4>,
        env:&Environment,
        check:&dyn Fn()->Result<()>,
    )->Result<ImageSurface>{
        self.render_pass([w,h],materials,projection,env,&mut Default::default(),check)
    }

    /// Render with caller-owned depth. Color contains this pass only.
    pub fn render_pass(
        &self,
        [w,h]:[u32;2],
        materials:&[Material],
        projection:Option<Mat4>,
        env:&Environment,
        attachment:&mut crate::depth_stencil::DepthStencil,
        check:&dyn Fn()->Result<()>,
    )->Result<ImageSurface>{
        self.draw_pass([w,h], materials, projection, env, attachment, false, check)
    }

    /// Sample both axes periodically, including the bilinear taps at a seam.
    pub fn render_repeating(&self, size: [u32; 2], check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        self.draw_pass(size, &[], None, &Environment::default(), &mut Default::default(), true, check)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pass(
        &self, [w,h]: [u32;2], materials: &[Material], projection: Option<Mat4>,
        env: &Environment, attachment: &mut crate::depth_stencil::DepthStencil,
        repeat: bool, check: &dyn Fn() -> Result<()>,
    ) -> Result<ImageSurface> {
        let vp=match projection{Some(m)=>m,None=>self.camera.matrix()?};
        ensure!(vp.is_finite(),"invalid projection");
        ensure!(env.planes.len()<=8 && env.planes.iter().flatten().all(|x|x.is_finite()),"invalid clipping planes");
        ensure!(env.points.len()<=32 && env.points.iter().all(|p|
            p.position.iter().all(|x|x.is_finite()) && p.radius.is_finite() && p.radius>0.), "invalid point lights");

        ensure!(
            materials.is_empty() || materials.len() == self.objects.len(),
            "material count"
        );
        check()?;
        let eye = Vec3::from(self.camera.transform.position);
        let ortho = matches!(self.camera.lens, Lens::Orthographic { .. }).then(|| {
            self.camera
                .target
                .map_or_else(
                    || self.camera.transform.matrix().transform_vector3(Vec3::Z),
                    |t| eye - Vec3::from(t),
                )
                .normalize_or_zero()
        });
        let n = rgba_len(w, h)? / 4;
        ensure!(
            self.objects.len() <= 512 && self.lights.len() <= 32,
            "scene size limit"
        );
        attachment.resize([w,h])?;
        attachment.triangles=0;
        let depth=&mut attachment.depth;
        let mut pixels = self.clear.repeat(n);
        let mut remaining = 65536usize;
        for (index, obj) in self.objects.iter().enumerate() {
            let effect=env.effects.get(index);
            let fog=effect.and_then(|e|e.fog);
            if let Some(f)=fog {
                ensure!(f.density.map_or(f.start.is_finite() && f.end.is_finite() && f.start<f.end, |d|d.is_finite() && d>=0.),"invalid fog range");
            }
            let material = materials.get(index).copied().unwrap_or_default();
            ensure!(
                material.wireframe.is_finite() && material.wireframe >= 0.,
                "invalid wireframe width"
            );
            if let Some(t) = &obj.texture {
                t.validate()?;
            }
            let model = obj.chain.iter().fold(Mat4::IDENTITY, |m, t| m * t.matrix());
            ensure!(
                model.is_finite() && obj.opacity.is_finite(),
                "nonfinite mesh"
            );
            let base = Vec3::from(obj.color.map(|v| v as f32 / 255.));
            let smooth = obj.lit
                && matches!(obj.shape, Shape::Sphere { .. })
                && !material.flat
                && model.determinant().abs() > 1e-12;
            let normals = if smooth {
                model.inverse().transpose()
            } else {
                Mat4::IDENTITY
            };
            triangles(obj.shape.clone(), |tri| {
                check()?;
                remaining = remaining.checked_sub(1).context("triangle budget")?;
                let world = tri.map(|(p, uv)| (model.transform_point3(p), uv));
                let face = (world[1].0 - world[0].0)
                    .cross(world[2].0 - world[0].0)
                    .normalize_or_zero();
                let vertices = std::array::from_fn(|i| {
                    let (p, [u, v]) = world[i];
                    let normal = if smooth {
                        normals.transform_vector3(tri[i].0).normalize_or_zero()
                    } else {
                        face
                    };
                    let mut attr = [
                        u, v, p.x, p.y, p.z, normal.x, normal.y, normal.z, 0., 0., 0.,
                    ];
                    attr[8 + i] = 1.;
                    Vertex {
                        clip: (vp * p.extend(1.)).to_array(),
                        attributes: attr,
                    }
                });
                attachment.triangles+=1;
                rasterize(
                    vertices,
                    w as usize,
                    h as usize,
                    Cull::None,
                    |idx, z, a, dx, dy| {
                        if z >= depth[idx] {
                            return;
                        }
                        // Original triangle coordinates survive homogeneous clipping,
                        // so clipping planes do not acquire artificial wire edges.
                        if material.wireframe > 0.
                            && !(8..11).any(|i| {
                                let gradient = dx[i] * dx[i] + dy[i] * dy[i];
                                gradient > 0.
                                    && 4. * a[i] * a[i] <= material.wireframe.powi(2) * gradient
                            })
                        {
                            return;
                        }
                        let (u, v) = (a[0], a[1]);
                        let mut rgba = [255.; 4];
                        if let Some(t) = &obj.texture {
                            let [tw, th] = t.size;
                            let address = |i: i32, n: u32| if repeat {
                                i.rem_euclid(n as i32) as u32
                            } else {
                                i.clamp(0, n as i32 - 1) as u32
                            };
                            let coord = |x: f32| if repeat { x.rem_euclid(1.) } else { x };
                            rgba = bilinear_at(coord(u) * tw as f32 - 0.5, coord(v) * th as f32 - 0.5, |x, y| {
                                let at = ((address(y, th) * tw + address(x, tw)) * 4) as usize;
                                std::array::from_fn(|i| t.rgba[at + i] as f32)
                            });
                        }
                        let point=Vec3::new(a[2],a[3],a[4]);
                        if env.planes.iter().any(|&[x,y,z,d]|point.dot(Vec3::new(x,y,z))+d<0.) {return}
                        if let Some([top,bottom])=effect.and_then(|e|e.gradient) {
                            let t=a[1].clamp(0.,1.);
                            for k in 0..4 {
                                rgba[k]*=(top[k] as f32*(1.-t)+bottom[k] as f32*t)/255.;
                            }
                        }
                        let alpha = (rgba[3] * obj.opacity / 255.).clamp(0., 1.);
                        if alpha <= 0. {
                            return;
                        }
                        let albedo = base * Vec3::new(rgba[0], rgba[1], rgba[2]) / 255.;
                        let color = if obj.lit {
                            let normal = Vec3::new(a[5], a[6], a[7]).normalize_or_zero();
                            let view = ortho.unwrap_or_else(|| {
                                (eye - Vec3::new(a[2], a[3], a[4])).normalize_or_zero()
                            });
                            let local=env.points.iter().filter_map(|l|{
                                let v=Vec3::from(l.position)-point;
                                let intensity=(1.-v.length()/l.radius).max(0.);
                                (intensity>0.).then_some(Light{direction:Some(v.to_array()),color:l.color,intensity})
                            });
                            material.shade(self.lights.iter().copied().chain(local), albedo, normal, view)
                        } else {
                            albedo
                        };
                        let color=if let Some(f)=fog{
                            let distance=eye.distance(point);
                            let amount=match f.density {
                                None=>((distance-f.start)/(f.end-f.start)).clamp(0.,1.),
                                Some(d)=>1.-(-d*distance).exp(),
                            };
                            color.lerp(rgb(f.color),amount)
                        }else{color};
                        let dest = &mut pixels[idx * 4..idx * 4 + 4];
                        let under = dest[3] as f32 / 255. * (1. - alpha);
                        for k in 0..3 {
                            dest[k] = ((255. * color[k] * alpha + dest[k] as f32 * under)
                                / (alpha + under))
                                .round() as u8;
                        }
                        dest[3] = ((alpha + under) * 255.).round() as u8;
                        depth[idx] = z;
                    },
                );
                Ok(())
            })?;
        }
        Ok(ImageSurface {
            width: w,
            height: h,
            rgba: pixels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conductor_response_depends_on_view_and_roughness() {
        let lights = [Light {
            direction: Some([0., 0., 1.]),
            color: [255; 3],
            intensity: 1.,
        }];
        let red = Vec3::X;
        let specular = |roughness, view| {
            Material {
                shading: Shading::Standard {
                    roughness,
                    metalness: 1.,
                },
                ..Default::default()
            }
            .shade(lights, red, Vec3::Z, view)
        };
        let smooth = specular(0.3, Vec3::Z);
        assert!(smooth.is_finite() && smooth.x > specular(0.9, Vec3::Z).x);
        assert_eq!(smooth.y, 0.);
        assert!(smooth.x > specular(0.3, (Vec3::Z + Vec3::X).normalize()).x);
    }
}
