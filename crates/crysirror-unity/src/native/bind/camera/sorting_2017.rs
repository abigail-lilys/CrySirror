// SPDX-License-Identifier: MPL-2.0
//! The original 2017 sorting payload exposes both an activation/render
//! history matrix and the current non-jittered one. Queries never advance
//! history; ordinary camera callbacks can query this data recursively.
use super::{CLASS_CAMERA, Engine, Mat4, R, Runtime, Shared, Value, on, props, view};
use crate::native::bind::{extras::put_fields, graphics::gpu_projection};
use crysirror_dotnet::clr::Error;
use glam::Vec4;
use std::collections::BTreeMap;

const VERSION: &str = "2017.4.24f1";

/// Retail graphics-device implementations differ. Normal CrySirror uses
/// its D3D11/reversed-Z profile; the installed original's NullGfx oracle
/// uses non-reversed [0,1] depth. Both use the target-texture Y convention
/// for this call (658BC0 -> 65A080, GPU device slot +170).
pub(super) fn projection(e: &Engine, p: Mat4) -> R<Mat4> {
    if e.gfx()?.cameras.sort_2017.reversed_depth {
        return Ok(gpu_projection(p, true));
    }
    Ok(Mat4::from_cols(
        Vec4::X,
        -Vec4::Y,
        Vec4::new(0., 0., 0.5, 0.),
        Vec4::new(0., 0., 0.5, 1.),
    ) * p)
}

pub(crate) fn strip_clone_overrides(fields: &mut crate::managed::Fields) {
    for k in [
        "crysirror.projection",
        "crysirror.nonJittered",
        "crysirror.worldToCamera",
        "crysirror.aspect",
        "crysirror.layerCullDistances",
        "crysirror.layerCullSpherical",
    ] {
        super::reset_override(fields, k);
    }
}

pub(crate) fn active(e: &Engine) -> bool {
    matches!(e.unity_version.as_str(), VERSION | "5.6.2f1" | "5.6.7f1")
}

pub(crate) struct History {
    cameras: BTreeMap<i32, Entry>,
    reversed_depth: bool,
}
impl Default for History {
    fn default() -> Self {
        // Keep the advertised graphics profile and script-visible sorting
        // output in the same clip-coordinate convention.
        Self {
            cameras: BTreeMap::new(),
            reversed_depth: true,
        }
    }
}

struct Entry {
    enabled: bool,
    previous: Mat4,
    submitted: Option<Mat4>,
}

impl History {
    pub(crate) fn remove(&mut self, id: i32) {
        self.cameras.remove(&id);
    }

    fn previous(&self, id: i32) -> Mat4 {
        self.cameras
            .get(&id)
            .map_or(Mat4::ZERO, |record| record.previous)
    }

    // 4DB11A -> 34EDA0 -> 313C50: only the registered camera lists advance,
    // and only an actual render can replace the last sample.
    fn frame_boundary(&mut self) {
        for record in self.cameras.values_mut().filter(|r| r.enabled) {
            if let Some(matrix) = record.submitted.take() {
                record.previous = matrix;
            }
        }
    }
}

pub(crate) fn frame_boundary(e: &Engine) -> R<()> {
    if active(e) {
        e.gfx()?.cameras.sort_2017.frame_boundary();
    }
    Ok(())
}

pub(crate) fn refresh(e: &Engine, id: i32) -> R<()> {
    if !active(e) {
        return Ok(());
    }
    let enabled = {
        let w = e.world()?;
        let Ok(obj) = w.obj(id) else { return Ok(()) };
        if obj.class != CLASS_CAMERA {
            return Ok(());
        }
        let crate::native::world::Kind::Component(c) = &obj.kind else {
            return Ok(());
        };
        c.enabled
            && w.active_in_hierarchy(c.go)
            && w.go(c.go)
                .is_ok_and(|g| g.scene != crate::native::loader::ASSET_SCENE)
    };
    {
        let mut gfx = e.gfx()?;
        let Some(record) = gfx.cameras.sort_2017.cameras.get_mut(&id) else {
            if !enabled {
                return Ok(());
            }
            drop(gfx);
            return snapshot_activation(e, id);
        };
        if record.enabled == enabled {
            return Ok(());
        }
        if !enabled {
            record.enabled = false;
            record.submitted = None;
            return Ok(());
        }
    }
    snapshot_activation(e, id)
}

// 303C20 -> 30C120 uses the real camera projection and view, recorded when
// the native camera joins an active render list. Re-enable snapshots again.
fn snapshot_activation(e: &Engine, id: i32) -> R<()> {
    let v = view(e, id)?;
    let matrix = projection(e, v.projection)? * v.world_to_camera;
    e.gfx()?.cameras.sort_2017.cameras.insert(
        id,
        Entry {
            enabled: true,
            previous: matrix,
            submitted: None,
        },
    );
    Ok(())
}

pub(crate) fn refresh_objects(e: &Engine, gos: &[i32]) -> R<()> {
    if !active(e) {
        return Ok(());
    }
    let cameras = {
        let w = e.world()?;
        gos.iter()
            .filter_map(|&go| w.go(go).ok())
            .flat_map(|g| g.components.iter().copied())
            .filter(|&id| w.obj(id).is_ok_and(|o| o.class == CLASS_CAMERA))
            .collect::<Vec<_>>()
    };
    for id in cameras {
        refresh(e, id)?;
    }
    Ok(())
}

pub(super) fn rendered(e: &Engine, id: i32, vp: Mat4) -> R<()> {
    if let Some(record) = e
        .gfx()?
        .cameras
        .sort_2017
        .cameras
        .get_mut(&id)
        .filter(|r| r.enabled)
    {
        record.submitted = Some(vp);
    }
    Ok(())
}

fn null_camera() -> Error {
    Error::Managed {
        type_name: "System.NullReferenceException".into(),
        message: String::new(),
        stack_trace: Vec::new(),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !active(e) {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.Experimental.Rendering.DrawRendererSettings",
        &["InitializeSortSettings"],
        2,
        true,
        |e, vm, a| {
            let (id, position) = {
                let w = e.world()?;
                let id = w.id(&a[0]).map_err(|_| null_camera())?;
                if w.obj(id)?.class != CLASS_CAMERA {
                    return Err(null_camera());
                }
                (id, w.world_position(w.transform_of(w.owner(id)?)?)?)
            };
            let v = view(e, id)?;
            let (f, _) = props::component_fields(e, id)?;
            let nonj = props::floats(props::field(&f, "crysirror.nonJittered"), 16)
                .map_or(v.projection, |m| Mat4::from_cols_slice(&m));
            let ortho = match props::num(props::field(&f, "crysirror.transparencySortMode"))
                .unwrap_or(0.) as i32
            {
                1 => false,
                2 => true,
                _ => f.bool("orthographic").unwrap_or(false),
            };
            let previous = e.gfx()?.cameras.sort_2017.previous(id);
            let matrix = |vm: &mut Runtime, m: Mat4| {
                e.layouts
                    .make(vm, "UnityEngine.Matrix4x4", &m.to_cols_array())
            };
            let fields = [
                ("worldToCameraMatrix", matrix(vm, v.world_to_camera)?),
                ("cameraPosition", e.layouts.new_vec3(vm, position)?),
                ("flags", Value::I32(0)),
                ("_sortOrthographic", Value::I32(ortho as i32)),
                ("_previousVPMatrix", matrix(vm, previous)?),
                (
                    "_nonJitteredVPMatrix",
                    matrix(vm, projection(e, nonj)? * v.world_to_camera)?,
                ),
            ];
            // 5.6 ends at _sortOrthographic and has no VP history.
            let count = if e.unity_version.starts_with("5.") { 4 } else { fields.len() };
            put_fields(vm, &a[1], &fields[..count])?;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::{MethodHandle, value::ManagedByRef};
    use glam::{EulerRot, Quat, Vec3};
    use std::{env, fs, path::PathBuf};

    struct Fixture {
        vm: Runtime,
        e: Shared,
        module: usize,
        init: MethodHandle,
    }

    impl Fixture {
        fn new() -> anyhow::Result<Self> {
            let md = PathBuf::from(env::var_os("UNITY_MODULES_2017").context("installed EC")?);
            let mut vm = Runtime::with_game_config(Default::default());
            vm.load_assembly(&fs::read(md.join("mscorlib.dll"))?)?;
            let module = vm.load_assembly(&fs::read(md.join("UnityEngine.CoreModule.dll"))?)?;
            let e = session::empty_engine(VERSION, [1290, 683]);
            // Recreate the original -nographics graphics-device convention.
            e.gfx()?.cameras.sort_2017.reversed_depth = false;
            bind::install(&mut vm, &e);
            let scene = e
                .world()?
                .new_scene("OriginalFixture", "OriginalFixture.unity", 0);
            e.world()?.active_scene = scene;
            let init = vm.find_method(
                module,
                "UnityEngine.Experimental.Rendering.DrawRendererSettings",
                "InitializeSortSettings",
                2,
            )?;
            Ok(Self {
                vm,
                e,
                module,
                init,
            })
        }
        fn go(&mut self, name: &str) -> anyhow::Result<i32> {
            Ok(bind::core::create_game_object(
                &self.e,
                &mut self.vm,
                None,
                name,
                false,
            )?)
        }
        fn add_camera(&mut self, go: i32) -> anyhow::Result<i32> {
            let ty = self.vm.find_type(self.module, "UnityEngine.Camera")?;
            Ok(bind::core::add_component(&self.e, &mut self.vm, go, &ty)?)
        }
        fn call(&mut self, ty: &str, method: &str, id: i32, args: &[Value]) -> anyhow::Result<()> {
            let m = self.vm.find_method(self.module, ty, method, args.len())?;
            let mut values = vec![self.e.world()?.wrapper(id)?];
            values.extend_from_slice(args);
            self.vm.invoke(m, &values)?;
            Ok(())
        }
        fn camera(&mut self, method: &str, id: i32, value: Value) -> anyhow::Result<()> {
            self.call("UnityEngine.Camera", method, id, &[value])
        }
        fn position(&mut self, go: i32, pos: Vec3) -> anyhow::Result<()> {
            let tr = self.e.world()?.transform_of(go)?;
            let arg = self.e.layouts.new_vec3(&mut self.vm, pos)?;
            self.call("UnityEngine.Transform", "set_position", tr, &[arg])
        }
        fn rotation(&mut self, go: i32, rot: Quat) -> anyhow::Result<()> {
            let tr = self.e.world()?.transform_of(go)?;
            let arg =
                self.e
                    .layouts
                    .make(&mut self.vm, "UnityEngine.Quaternion", &rot.to_array())?;
            self.call("UnityEngine.Transform", "set_rotation", tr, &[arg])
        }
        fn active(&mut self, go: i32, active: bool) -> anyhow::Result<()> {
            self.call(
                "UnityEngine.GameObject",
                "SetActive",
                go,
                &[Value::I32(active as i32)],
            )
        }
        fn enabled(&mut self, camera: i32, enabled: bool) -> anyhow::Result<()> {
            self.call(
                "UnityEngine.Behaviour",
                "set_enabled",
                camera,
                &[Value::I32(enabled as i32)],
            )
        }
        fn parent(&mut self, go: i32, parent: Option<i32>) -> anyhow::Result<()> {
            let (tr, wrapper) = {
                let w = self.e.world()?;
                (
                    w.transform_of(go)?,
                    w.wrapper_opt(parent.map(|id| w.transform_of(id)).transpose()?),
                )
            };
            self.call(
                "UnityEngine.Transform",
                "SetParent",
                tr,
                &[wrapper, Value::I32(0)],
            )
        }
        fn clone(&mut self, go: i32, parent: Option<i32>) -> anyhow::Result<(i32, i32)> {
            let (source, parent) = {
                let w = self.e.world()?;
                (
                    w.wrapper(go)?,
                    parent.map(|id| w.transform_of(id)).transpose()?,
                )
            };
            let copy = bind::core::clone_object(&self.e, &mut self.vm, &source, parent)?;
            let w = self.e.world()?;
            let go = w.id(&copy)?;
            let camera = w
                .go(go)?
                .components
                .iter()
                .copied()
                .find(|&id| w.obj(id).is_ok_and(|o| o.class == CLASS_CAMERA))
                .context("cloned camera")?;
            Ok((go, camera))
        }
        fn matrix_property(&mut self, method: &str, id: i32, m: Mat4) -> anyhow::Result<()> {
            let arg =
                self.e
                    .layouts
                    .make(&mut self.vm, "UnityEngine.Matrix4x4", &m.to_cols_array())?;
            self.camera(method, id, arg)
        }
        fn result(&mut self, camera: Value) -> anyhow::Result<Value> {
            let ty = self.vm.find_type(
                self.module,
                "UnityEngine.Experimental.Rendering.DrawRendererSortSettings",
            )?;
            let initial = self.vm.default_value(&ty)?;
            let boxed = self.vm.box_value(initial, &ty)?.as_object()?;
            let _root = self.vm.root(boxed)?;
            let place = ManagedByRef::Boxed(boxed);
            self.vm
                .invoke(self.init.clone(), &[camera, Value::ByRef(place.clone())])?;
            Ok(self.vm.read_byref(&place)?)
        }
        fn values(
            &mut self,
            id: i32,
        ) -> anyhow::Result<(i32, bool, [f32; 3], [f32; 16], [f32; 16], [f32; 16])> {
            let camera = self.e.world()?.wrapper(id)?;
            let s = self.result(camera)?;
            let field = |name| bind::extras::get_field(&self.vm, &s, name);
            let (flags, ortho) = (
                field("flags")?.as_i32()?,
                field("_sortOrthographic")?.as_i32()? != 0,
            );
            let (position, view, prev, now) = (
                field("cameraPosition")?,
                field("worldToCameraMatrix")?,
                field("_previousVPMatrix")?,
                field("_nonJitteredVPMatrix")?,
            );
            let position = self.e.layouts.vec3(&mut self.vm, &position)?.to_array();
            let mut mat = |v: &Value| -> anyhow::Result<[f32; 16]> {
                Ok(self.e.layouts.mat4(&mut self.vm, v)?.to_cols_array())
            };
            Ok((flags, ortho, position, mat(&view)?, mat(&prev)?, mat(&now)?))
        }
    }

    fn eq_floats(key: &str, actual: &[f32], expected: &[&str]) -> anyhow::Result<()> {
        assert_eq!(actual.len(), expected.len(), "{key}");
        for (i, (&value, s)) in actual.iter().zip(expected).enumerate() {
            let target: f32 = s.parse()?;
            let tolerance = 3e-5 * (1. + target.abs());
            assert!(
                (value - target).abs() <= tolerance,
                "{key}[{i}] {value} != {target}"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed 2017 CoreModule and same-player sort/history oracle"]
    fn ec2017_srp_sort_matches_retail() -> anyhow::Result<()> {
        let q =
            PathBuf::from(env::var_os("UNITY_2017_SRP_SORT_ORACLE_DIR").context("Wine outputs")?);
        let sort = fs::read_to_string(q.join("sort-retail.txt"))?;
        let extra = fs::read_to_string(q.join("history-extra-retail.txt"))?;
        let history = fs::read_to_string(q.join("history-retail.txt"))?;
        let mut f = Fixture::new()?;
        let mut sort_rows = 0;
        let mut sort_case = |f: &mut Fixture, id: i32, name: &str| -> anyhow::Result<()> {
            let mut lines = sort
                .lines()
                .skip_while(|line| !line.starts_with(&format!("{name} ")));
            let tags = lines
                .next()
                .context("sort original")?
                .split_whitespace()
                .collect::<Vec<_>>();
            let (flags, ortho, pos, view, prev, nonj) = f.values(id)?;
            assert_eq!(flags, tags[1].parse::<i32>()?, "{name}");
            assert_eq!(ortho, tags[2] == "True", "{name}");
            eq_floats(name, &pos, &tags[3..])?;
            for (values, prefix) in [(&view, "view"), (&prev, "prev"), (&nonj, "nonj")] {
                let mut line = lines.next().context("sort matrix")?.split_whitespace();
                assert_eq!(line.next(), Some(prefix), "{name}");
                eq_floats(
                    &format!("{name}/{prefix}"),
                    values,
                    &line.collect::<Vec<_>>(),
                )?;
            }
            sort_rows += 1;
            Ok(())
        };
        let g = f.go("scope")?;
        let c = f.add_camera(g)?;
        sort_case(&mut f, c, "default")?;
        f.position(g, Vec3::new(4., -2., 7.))?;
        f.rotation(
            g,
            Quat::from_euler(
                EulerRot::YXZ,
                35f32.to_radians(),
                15f32.to_radians(),
                (-9f32).to_radians(),
            ),
        )?;
        for (name, x) in [
            ("set_aspect", 1.5),
            ("set_fieldOfView", 72.),
            ("set_nearClipPlane", 0.67),
            ("set_farClipPlane", 123.),
        ] {
            f.camera(name, c, Value::F32(x))?;
        }
        sort_case(&mut f, c, "perspective")?;
        f.camera("set_orthographic", c, Value::I32(1))?;
        f.camera("set_orthographicSize", c, Value::F32(4.3))?;
        sort_case(&mut f, c, "ortho")?;
        for m in [0, 1, 2, 3, 99, -1] {
            f.camera("set_transparencySortMode", c, Value::I32(m))?;
            sort_case(&mut f, c, &format!("mode{m}"))?;
        }
        f.camera("set_transparencySortMode", c, Value::I32(0))?;
        f.camera("set_orthographic", c, Value::I32(0))?;
        let proj = view(&f.e, c)?.projection;
        let mut custom = proj;
        custom.z_axis.x = 0.11;
        custom.w_axis.y = -0.31;
        custom.y_axis.z = 0.22;
        f.matrix_property("set_projectionMatrix", c, custom)?;
        sort_case(&mut f, c, "customProj")?;
        let mut nj = proj;
        nj.z_axis.x = -0.15;
        nj.w_axis.x = 0.05;
        nj.w_axis.y = 0.21;
        f.matrix_property("set_nonJitteredProjectionMatrix", c, nj)?;
        sort_case(&mut f, c, "customNonJitter")?;
        let custom_view = Mat4::from_scale_rotation_translation(
            Vec3::new(1., 2., 0.25),
            Quat::from_euler(
                EulerRot::YXZ,
                17f32.to_radians(),
                4f32.to_radians(),
                (-1f32).to_radians(),
            ),
            Vec3::new(-10., 1., 2.),
        );
        f.matrix_property("set_worldToCameraMatrix", c, custom_view)?;
        sort_case(&mut f, c, "customView")?;
        let rt = f.vm.find_type(f.module, "UnityEngine.RenderTexture")?;
        let rt = Value::Object(f.vm.new_object(&rt)?);
        let m =
            f.vm.find_method(f.module, "UnityEngine.RenderTexture", ".ctor", 3)?;
        f.vm.invoke(
            m,
            &[rt.clone(), Value::I32(64), Value::I32(64), Value::I32(24)],
        )?;
        f.camera("set_targetTexture", c, rt)?;
        sort_case(&mut f, c, "renderTextureTarget")?;
        assert_eq!(sort_rows, 13);
        let old = f.e.world()?.wrapper(c)?;
        crate::native::lifecycle::destroy_now(&f.e, &mut f.vm, c)?;
        for v in [Value::Null, old] {
            let err = f.result(v).unwrap_err();
            assert!(
                err.to_string().contains("NullReferenceException")
                    && !err.to_string().contains("GetRef"),
                "{err}"
            );
        }

        let mut rows = 0;
        let mut row =
            |f: &mut Fixture, id: i32, name: &str, oracle: &str| -> anyhow::Result<Mat4> {
                let line = oracle
                    .lines()
                    .find(|s| s.starts_with(&format!("{name} ")))
                    .context("history original")?;
                let words = line.split_whitespace().collect::<Vec<_>>();
                assert_eq!((words[2], words[19]), ("prev", "now"));
                let (_, _, _, _, prev, now) = f.values(id)?;
                eq_floats(&format!("{name}/prev"), &prev, &words[3..19])?;
                eq_floats(&format!("{name}/now"), &now, &words[20..])?;
                rows += 1;
                Ok(Mat4::from_cols_array(&now))
            };
        let g = f.go("C")?;
        f.position(g, Vec3::new(1., 2., 3.))?;
        let c = f.add_camera(g)?;
        row(&mut f, c, "addMoved", &history)?;
        f.camera("set_aspect", c, Value::F32(1.7))?;
        f.camera("set_fieldOfView", c, Value::F32(75.))?;
        f.position(g, Vec3::new(2., 4., 6.))?;
        row(&mut f, c, "changed", &history)?;
        f.call("UnityEngine.Camera", "Render", c, &[])?;
        row(&mut f, c, "render", &history)?;
        f.camera("set_fieldOfView", c, Value::F32(13.))?;
        f.position(g, Vec3::new(3., 6., 9.))?;
        let last = row(&mut f, c, "changed2", &history)?;
        f.call("UnityEngine.Camera", "Render", c, &[])?;
        row(&mut f, c, "render2", &history)?;
        let (gc, cc) = f.clone(g, None)?;
        row(&mut f, cc, "clone", &history)?;
        f.active(gc, false)?;
        row(&mut f, cc, "cloneInactive", &history)?;
        f.active(gc, true)?;
        row(&mut f, cc, "cloneActive", &history)?;
        let g2 = f.go("D")?;
        f.active(g2, false)?;
        f.position(g2, Vec3::new(5., 10., 15.))?;
        let c2 = f.add_camera(g2)?;
        row(&mut f, c2, "addedInactive", &history)?;
        f.camera("set_fieldOfView", c2, Value::F32(80.))?;
        f.active(g2, true)?;
        row(&mut f, c2, "activated", &history)?;
        // An actual submit, unlike the original Null player's no-target
        // Camera.Render, queues exactly one sample; a query cannot latch it.
        let previous = f.values(c)?.4;
        frame_boundary(&f.e)?;
        assert_eq!(f.values(c)?.4, previous);
        rendered(&f.e, c, last)?;
        assert_eq!(f.values(c)?.4, previous);
        frame_boundary(&f.e)?;
        assert_eq!(Mat4::from_cols_array(&f.values(c)?.4), last);

        let a = f.go("parent")?;
        f.active(a, false)?;
        let g = f.go("camera")?;
        f.position(g, Vec3::new(8., 4., 12.))?;
        let c = f.add_camera(g)?;
        f.enabled(c, false)?;
        f.camera("set_fieldOfView", c, Value::F32(55.))?;
        f.position(g, Vec3::new(2., 3., 4.))?;
        row(&mut f, c, "disabledEdited", &extra)?;
        f.enabled(c, true)?;
        row(&mut f, c, "enabled", &extra)?;
        f.enabled(c, true)?;
        f.position(g, Vec3::new(6., 7., 8.))?;
        f.enabled(c, true)?;
        row(&mut f, c, "enabledRepeated", &extra)?;
        f.parent(g, Some(a))?;
        f.camera("set_fieldOfView", c, Value::F32(67.))?;
        row(&mut f, c, "reparentOff", &extra)?;
        f.parent(g, None)?;
        row(&mut f, c, "reparentOn", &extra)?;
        f.active(g, false)?;
        f.position(g, Vec3::new(7., 7., 8.))?;
        row(&mut f, c, "disabledActiveEdited", &extra)?;
        let (gc, cc) = f.clone(g, None)?;
        row(&mut f, cc, "cloneFromInactive", &extra)?;
        f.active(gc, true)?;
        row(&mut f, cc, "cloneActivate", &extra)?;
        f.active(g, true)?;
        f.camera("set_aspect", c, Value::F32(1.54))?;
        let mut proj = view(&f.e, c)?.projection;
        proj.z_axis.x = 0.15;
        let mut custom_view = view(&f.e, c)?.world_to_camera;
        custom_view.w_axis.y = 9.;
        let mut nonj = proj;
        nonj.y_axis.y = 2.5;
        for (setter, m) in [
            ("set_projectionMatrix", proj),
            ("set_worldToCameraMatrix", custom_view),
            ("set_nonJitteredProjectionMatrix", nonj),
        ] {
            f.matrix_property(setter, c, m)?;
        }
        row(&mut f, c, "customSource", &extra)?;
        let (_, cc) = f.clone(g, None)?;
        row(&mut f, cc, "customClone", &extra)?;
        let a = f.go("movedparent")?;
        f.position(a, Vec3::new(-2., 0., -3.))?;
        let (_, cc) = f.clone(g, Some(a))?;
        row(&mut f, cc, "parentedClone", &extra)?;
        assert_eq!(rows, 21);

        // The original device adjust at 5A6310 has a separate reversed
        // depth branch. The oracle toggled only the identified clip flag
        // (GraphicsCaps +E1) inside a disposable -nographics process and
        // restored it after each call; no real GPU rendering is implied.
        let depth = fs::read_to_string(q.join("clip-depth-retail.txt"))?;
        let first_id = c;
        let first_previous = f.values(first_id)?.4;
        let mut profiled = Fixture::new()?;
        let g = profiled.go("depth")?;
        profiled.active(g, false)?;
        let c = profiled.add_camera(g)?;
        for (name, val) in [
            ("set_aspect", 1.33),
            ("set_fieldOfView", 61.),
            ("set_nearClipPlane", 0.42),
            ("set_farClipPlane", 333.),
        ] {
            profiled.camera(name, c, Value::F32(val))?;
        }
        for mode in [false, true] {
            profiled.e.gfx()?.cameras.sort_2017.reversed_depth = mode;
            profiled.active(g, true)?;
            let (_, _, _, _, prev, now) = profiled.values(c)?;
            let marker = format!(
                "depth {} reversed {}",
                mode as u8,
                if mode { "True" } else { "False" }
            );
            let mut line = depth.lines().skip_while(|line| *line != marker).skip(3);
            for (prefix, values) in [("prev", prev), ("now", now)] {
                let mut words = line
                    .next()
                    .context("depth modes oracle")?
                    .split_whitespace();
                assert_eq!(words.next(), Some(prefix));
                eq_floats(
                    &format!("{marker}/{prefix}"),
                    &values,
                    &words.collect::<Vec<_>>(),
                )?;
            }
            profiled.active(g, false)?;
        }
        // A separate engine keeps its own camera records even when instance
        // IDs happen to coincide. Queries did not mutate the first engine.
        assert_eq!(f.values(first_id)?.4, first_previous);
        Ok(())
    }
}
