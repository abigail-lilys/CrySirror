// SPDX-License-Identifier: MPL-2.0
//! Ruffle 2D backend for hosts without a second wgpu adapter. Only RGBA
//! leaves the owning movie worker. No platform handles are stored by SWF.
use crysirror_image::ImageSurface;
use ruffle_core::swf::{self, Color, FillStyle};
use ruffle_render::{
    backend::{
        BitmapCacheEntry, Context3D, Context3DProfile, PixelBenderOutput, PixelBenderTarget,
        RenderBackend, ShapeHandle, ShapeHandleImpl, ViewportDimensions,
    },
    bitmap::{
        Bitmap, BitmapHandle, BitmapHandleImpl, BitmapSource, PixelRegion, PixelSnapping,
        RgbaBufRead, SyncHandle,
    },
    commands::{CommandHandler, CommandList, RenderBlendMode},
    error::Error,
    matrix::Matrix,
    pixel_bender::{PixelBenderShader, PixelBenderShaderHandle},
    pixel_bender_support::PixelBenderShaderArgument,
    quality::StageQuality,
    shape_utils::{DistilledShape, DrawCommand, DrawPath, FillRule},
    transform::Transform,
};
use std::{any::Any, borrow::Cow, cell::RefCell, num::NonZeroU32, sync::Arc};
use tiny_skia as sk;

#[derive(Debug)]
struct Texture(RefCell<sk::Pixmap>);
impl BitmapHandleImpl for Texture {}
#[derive(Debug)]
struct Readback(sk::Pixmap);
impl SyncHandle for Readback {}
fn texture(h: &BitmapHandle) -> Option<&RefCell<sk::Pixmap>> {
    Some(&<dyn Any>::downcast_ref::<Texture>(&*h.0)?.0)
}
#[derive(Debug)]
struct Shape(Vec<Part>);
impl ShapeHandleImpl for Shape {}
#[derive(Debug)]
struct Part {
    path: sk::Path,
    style: FillStyle,
    bitmap: Option<BitmapHandle>,
    width: Option<f32>,
    rule: sk::FillRule,
}
fn path(commands: Vec<DrawCommand>, closed: bool) -> Option<sk::Path> {
    let mut b = sk::PathBuilder::new();
    let xy = |p: swf::Point<swf::Twips>| (p.x.to_pixels() as f32, p.y.to_pixels() as f32);
    for cmd in commands {
        let (x, y) = xy(cmd.end_point());
        match cmd {
            DrawCommand::MoveTo(_) => b.move_to(x, y),
            DrawCommand::LineTo(_) => b.line_to(x, y),
            DrawCommand::QuadraticCurveTo { control, .. } => {
                let (cx, cy) = xy(control);
                b.quad_to(cx, cy, x, y)
            }
            DrawCommand::CubicCurveTo {
                control_a,
                control_b,
                ..
            } => {
                let (a, b1) = xy(control_a);
                let (c, d) = xy(control_b);
                b.cubic_to(a, b1, c, d, x, y)
            }
        }
    }
    if closed {
        b.close();
    }
    b.finish()
}
fn matrix(m: Matrix) -> sk::Transform {
    sk::Transform::from_row(
        m.a,
        m.b,
        m.c,
        m.d,
        m.tx.to_pixels() as f32,
        m.ty.to_pixels() as f32,
    )
}
fn color(c: Color) -> sk::Color {
    sk::Color::from_rgba8(c.r, c.g, c.b, c.a)
}
fn surface(w: u32, h: u32) -> Result<sk::Pixmap, Error> {
    if u64::from(w) * u64::from(h) > 16_777_216 {
        return Err(Error::TooLarge);
    }
    sk::Pixmap::new(w, h).ok_or(Error::TooLarge)
}
fn bitmap(b: Bitmap<'_>) -> Result<sk::Pixmap, Error> {
    let mut p = surface(b.width(), b.height())?;
    let rgba = b.to_rgba();
    if p.data().len() != rgba.data().len() {
        return Err(Error::UnknownType);
    }
    p.data_mut().copy_from_slice(rgba.data());
    Ok(p)
}
// Bitmap storage is premultiplied, while Flash applies the color transform
// to straight channels. Never mutate the movie's shared texture.
fn tint<'a>(src: &'a sk::Pixmap, ct: &swf::ColorTransform) -> Cow<'a, sk::Pixmap> {
    if *ct == swf::ColorTransform::IDENTITY {
        return Cow::Borrowed(src);
    }
    let mut dst = src.clone();
    for px in dst.pixels_mut() {
        let c = px.demultiply();
        let c = ct
            * Color {
                r: c.red(),
                g: c.green(),
                b: c.blue(),
                a: c.alpha(),
            };
        *px = sk::ColorU8::from_rgba(c.r, c.g, c.b, c.a).premultiply();
    }
    Cow::Owned(dst)
}

pub(super) struct Renderer {
    dims: ViewportDimensions,
    frame: sk::Pixmap,
    quality: StageQuality,
    failed: bool,
}
impl Renderer {
    pub fn new([width, height]: [u32; 2]) -> anyhow::Result<Self> {
        Ok(Self {
            dims: ViewportDimensions {
                width,
                height,
                scale_factor: 1.,
            },
            frame: surface(width, height).map_err(|e| anyhow::anyhow!("{e}"))?,
            quality: StageQuality::High,
            failed: false,
        })
    }
    pub fn capture(&self) -> Option<ImageSurface> {
        if self.failed {
            return None;
        }
        let mut rgba = self.frame.data().to_vec();
        for p in rgba.chunks_exact_mut(4) {
            let a = p[3];
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = (u32::from(*c) * 255 / u32::from(a)).min(255) as u8;
                }
            }
        }
        Some(ImageSurface {
            width: self.frame.width(),
            height: self.frame.height(),
            rgba,
        })
    }
    fn render(&mut self, target: &mut sk::Pixmap, cmds: CommandList) {
        let mut canvas = Canvas {
            target,
            stack: vec![],
            failed: false,
            depth: 0,
            aa: self.quality != StageQuality::Low,
        };
        cmds.execute(&mut canvas);
        self.failed |= canvas.failed;
    }
}
impl RenderBackend for Renderer {
    fn viewport_dimensions(&self) -> ViewportDimensions {
        self.dims
    }
    fn set_viewport_dimensions(&mut self, d: ViewportDimensions) {
        self.dims = d;
    }
    fn register_shape(&mut self, s: DistilledShape, source: &dyn BitmapSource) -> ShapeHandle {
        let parts = s
            .paths
            .into_iter()
            .filter_map(|p| {
                let (style, path, width, rule) = match p {
                    DrawPath::Fill {
                        style,
                        commands,
                        winding_rule,
                    } => (
                        style,
                        path(commands, true)?,
                        None,
                        if winding_rule == FillRule::EvenOdd {
                            sk::FillRule::EvenOdd
                        } else {
                            sk::FillRule::Winding
                        },
                    ),
                    DrawPath::Stroke {
                        style,
                        is_closed,
                        commands,
                    } => (
                        style.fill_style(),
                        path(commands, is_closed)?,
                        Some(style.width().to_pixels() as f32),
                        sk::FillRule::Winding,
                    ),
                };
                let bitmap = if let FillStyle::Bitmap { id, .. } = style {
                    source.bitmap_handle(*id, self)
                } else {
                    None
                };
                Some(Part {
                    style: style.clone(),
                    path,
                    width,
                    rule,
                    bitmap,
                })
            })
            .collect();
        ShapeHandle(Arc::new(Shape(parts)))
    }
    fn submit_frame(&mut self, clear: Color, commands: CommandList, cache: Vec<BitmapCacheEntry>) {
        self.failed = false;
        for item in cache {
            if let Some(cell) = texture(&item.handle) {
                if !item.filters.is_empty() {
                    tracing::warn!("Flash software bitmap cache filters unavailable");
                }
                let mut image = cell.borrow().clone();
                image.fill(color(item.clear));
                self.render(&mut image, item.commands);
                cell.replace(image);
            }
        }
        let Ok(mut frame) = surface(self.dims.width, self.dims.height) else {
            self.failed = true;
            return;
        };
        frame.fill(color(clear));
        self.render(&mut frame, commands);
        self.frame = frame;
    }
    fn render_offscreen(
        &mut self,
        h: BitmapHandle,
        commands: CommandList,
        _: StageQuality,
        b: PixelRegion,
    ) -> Option<Box<dyn SyncHandle>> {
        let cell = texture(&h)?;
        let mut target = cell.borrow().clone();
        self.render(&mut target, commands);
        let result = target.clone_rect(sk::IntRect::from_xywh(
            b.x_min.try_into().ok()?,
            b.y_min.try_into().ok()?,
            b.width(),
            b.height(),
        )?)?;
        cell.replace(target);
        Some(Box::new(Readback(result)))
    }
    fn resolve_sync_handle(
        &mut self,
        handle: Box<dyn SyncHandle>,
        read: RgbaBufRead,
    ) -> Result<(), Error> {
        let image = &<dyn Any>::downcast_ref::<Readback>(&*handle)
            .ok_or(Error::UnknownType)?
            .0;
        read(image.data(), image.width() * 4);
        Ok(())
    }
    fn create_empty_texture(
        &mut self,
        w: NonZeroU32,
        h: NonZeroU32,
    ) -> Result<BitmapHandle, Error> {
        Ok(BitmapHandle(Arc::new(Texture(RefCell::new(surface(
            w.get(),
            h.get(),
        )?)))))
    }
    fn register_bitmap(&mut self, b: Bitmap<'_>) -> Result<BitmapHandle, Error> {
        Ok(BitmapHandle(Arc::new(Texture(RefCell::new(bitmap(b)?)))))
    }
    fn update_texture(
        &mut self,
        h: &BitmapHandle,
        b: Bitmap<'_>,
        r: PixelRegion,
    ) -> Result<(), Error> {
        let src = bitmap(b)?;
        let mut dst = texture(h).ok_or(Error::UnknownType)?.borrow_mut();
        if r.x_max > dst.width() || r.y_max > dst.height() || r.x_min > r.x_max || r.y_min > r.y_max
        {
            return Err(Error::TooLarge);
        }
        let width = dst.width() as usize;
        let stride = src.width() as usize;
        let full = src.width() == dst.width() && src.height() == dst.height();
        if !full && (r.width() != src.width() || r.height() != src.height()) {
            return Err(Error::UnknownType);
        }
        for y in r.y_min..r.y_max {
            let from = if full {
                y as usize * stride + r.x_min as usize
            } else {
                (y - r.y_min) as usize * stride
            };
            let to = y as usize * width + r.x_min as usize;
            let n = r.width() as usize;
            dst.pixels_mut()[to..to + n].copy_from_slice(&src.pixels()[from..from + n]);
        }
        Ok(())
    }
    fn debug_info(&self) -> Cow<'static, str> {
        Cow::Borrowed("CrySirror Flash 2D")
    }
    fn name(&self) -> &'static str {
        "CrySirror Flash 2D"
    }
    fn set_quality(&mut self, q: StageQuality) {
        self.quality = q;
    }
    fn create_context3d(&mut self, _: Context3DProfile) -> Result<Box<dyn Context3D>, Error> {
        Err(Error::Unimplemented("Flash Stage3D".into()))
    }
    fn run_pixelbender_shader(
        &mut self,
        _: PixelBenderShaderHandle,
        _: &[PixelBenderShaderArgument],
        _: &PixelBenderTarget,
    ) -> Result<PixelBenderOutput, Error> {
        Err(Error::Unimplemented("Flash Pixel Bender".into()))
    }
    fn compile_pixelbender_shader(
        &mut self,
        _: PixelBenderShader,
    ) -> Result<PixelBenderShaderHandle, Error> {
        Err(Error::Unimplemented("Flash Pixel Bender".into()))
    }
}

enum Clip {
    Writing(sk::Pixmap),
    Active(sk::Mask),
    Clearing,
}
struct Canvas<'a> {
    target: &'a mut sk::Pixmap,
    stack: Vec<Clip>,
    failed: bool,
    depth: usize,
    aa: bool,
}
impl Canvas<'_> {
    fn layer(&mut self, commands: CommandList) -> Option<sk::Pixmap> {
        let mut target = self.empty()?;
        let mut child = Canvas {
            target: &mut target,
            stack: vec![],
            depth: self.depth + self.stack.len() + 1,
            failed: false,
            aa: self.aa,
        };
        commands.execute(&mut child);
        self.failed |= child.failed;
        Some(target)
    }
    fn empty(&mut self) -> Option<sk::Pixmap> {
        let depth = self.depth + self.stack.len() + 1;
        if depth > 32 || self.target.data().len().saturating_mul(depth) > 96 << 20 {
            self.failed = true;
            return None;
        }
        sk::Pixmap::new(self.target.width(), self.target.height())
    }
    fn paint(&mut self, draw: impl FnOnce(&mut sk::Pixmap, Option<&sk::Mask>)) {
        match self.stack.last_mut() {
            Some(Clip::Writing(p)) => draw(p, None),
            Some(Clip::Active(m)) => draw(self.target, Some(m)),
            Some(Clip::Clearing) => {}
            None => draw(self.target, None),
        }
    }
    fn composite(&mut self, p: &sk::Pixmap, blend_mode: sk::BlendMode) {
        self.paint(|dst, m| {
            dst.draw_pixmap(
                0,
                0,
                p.as_ref(),
                &sk::PixmapPaint {
                    blend_mode,
                    ..Default::default()
                },
                sk::Transform::identity(),
                m,
            )
        })
    }
    fn part(&mut self, p: &Part, t: &Transform) {
        let ct = &t.color_transform;
        let mut paint = sk::Paint {
            anti_alias: self.aa,
            ..Default::default()
        };
        let original;
        let image;
        match &p.style {
            FillStyle::Color(c) => paint.set_color(color(ct * *c)),
            FillStyle::Bitmap {
                matrix: m,
                is_smoothed,
                is_repeating,
                ..
            } => {
                let Some(cell) = p.bitmap.as_ref().and_then(texture) else {
                    return;
                };
                original = cell.borrow();
                image = tint(&original, ct);
                let mut tr = matrix((*m).into());
                tr.sx /= 20.;
                tr.sy /= 20.;
                tr.kx /= 20.;
                tr.ky /= 20.;
                paint.shader = sk::Pattern::new(
                    image.as_ref().as_ref(),
                    if *is_repeating {
                        sk::SpreadMode::Repeat
                    } else {
                        sk::SpreadMode::Pad
                    },
                    if *is_smoothed {
                        sk::FilterQuality::Bilinear
                    } else {
                        sk::FilterQuality::Nearest
                    },
                    1.,
                    tr,
                );
            }
            FillStyle::LinearGradient(g)
            | FillStyle::RadialGradient(g)
            | FillStyle::FocalGradient { gradient: g, .. } => {
                let stops = g
                    .records
                    .iter()
                    .map(|r| sk::GradientStop::new(f32::from(r.ratio) / 255., color(ct * r.color)))
                    .collect();
                let spread = match g.spread {
                    swf::GradientSpread::Pad => sk::SpreadMode::Pad,
                    swf::GradientSpread::Repeat => sk::SpreadMode::Repeat,
                    swf::GradientSpread::Reflect => sk::SpreadMode::Reflect,
                };
                let tr = matrix(g.matrix.into());
                let r = 819.2;
                let shader = if matches!(p.style, FillStyle::LinearGradient(_)) {
                    sk::LinearGradient::new(
                        sk::Point::from_xy(-r, 0.),
                        sk::Point::from_xy(r, 0.),
                        stops,
                        spread,
                        tr,
                    )
                } else {
                    let focus = match &p.style {
                        FillStyle::FocalGradient { focal_point, .. } => focal_point.to_f32() * r,
                        _ => 0.,
                    };
                    sk::RadialGradient::new(
                        sk::Point::from_xy(focus, 0.),
                        0.0,
                        sk::Point::from_xy(0., 0.),
                        r,
                        stops,
                        spread,
                        tr,
                    )
                };
                let Some(shader) = shader else { return };
                paint.shader = shader;
            }
        }
        let tr = matrix(t.matrix);
        self.paint(|dst, m| {
            if let Some(width) = p.width {
                dst.stroke_path(
                    &p.path,
                    &paint,
                    &sk::Stroke {
                        width,
                        ..Default::default()
                    },
                    tr,
                    m,
                )
            } else {
                dst.fill_path(&p.path, &paint, p.rule, tr, m)
            }
        });
    }
}
impl CommandHandler for Canvas<'_> {
    fn render_bitmap(&mut self, h: BitmapHandle, t: Transform, smooth: bool, snap: PixelSnapping) {
        let Some(cell) = texture(&h) else {
            return;
        };
        let original = cell.borrow();
        let image = tint(&original, &t.color_transform);
        let mut tr = t.matrix;
        snap.apply(&mut tr);
        let paint = sk::PixmapPaint {
            opacity: 1.,
            quality: if smooth {
                sk::FilterQuality::Bilinear
            } else {
                sk::FilterQuality::Nearest
            },
            ..Default::default()
        };
        self.paint(|dst, m| dst.draw_pixmap(0, 0, image.as_ref().as_ref(), &paint, matrix(tr), m))
    }
    fn render_stage3d(&mut self, h: BitmapHandle, t: Transform) {
        self.render_bitmap(h, t, false, PixelSnapping::Never)
    }
    fn render_shape(&mut self, h: ShapeHandle, t: Transform) {
        if let Some(shape) = <dyn Any>::downcast_ref::<Shape>(&*h.0) {
            for p in &shape.0 {
                self.part(p, &t);
            }
        }
    }
    fn draw_rect(&mut self, c: Color, tr: Matrix) {
        let mut p = sk::Paint::default();
        p.set_color(color(c));
        self.paint(|dst, m| {
            dst.fill_rect(
                sk::Rect::from_xywh(0., 0., 1., 1.).unwrap(),
                &p,
                matrix(tr),
                m,
            )
        })
    }
    fn draw_line(&mut self, c: Color, m: Matrix) {
        ruffle_render::lines::emulate_line(self, c, m)
    }
    fn draw_line_rect(&mut self, c: Color, m: Matrix) {
        ruffle_render::lines::emulate_line_rect(self, c, m)
    }
    fn render_alpha_mask(&mut self, content: CommandList, mask: CommandList) {
        if let Some(mut p) = self.layer(content)
            && let Some(mask) = self.layer(mask)
        {
            p.apply_mask(&sk::Mask::from_pixmap(mask.as_ref(), sk::MaskType::Alpha));
            self.composite(&p, sk::BlendMode::SourceOver);
        }
    }
    fn push_mask(&mut self) {
        if let Some(p) = self.empty() {
            self.stack.push(Clip::Writing(p));
        }
    }
    fn activate_mask(&mut self) {
        if let Some(Clip::Writing(mut p)) = self.stack.pop() {
            if let Some(Clip::Active(m)) = self.stack.last() {
                p.apply_mask(m);
            }
            self.stack.push(Clip::Active(sk::Mask::from_pixmap(
                p.as_ref(),
                sk::MaskType::Alpha,
            )));
        }
    }
    fn deactivate_mask(&mut self) {
        if let Some(c) = self.stack.last_mut() {
            *c = Clip::Clearing;
        }
    }
    fn pop_mask(&mut self) {
        self.stack.pop();
    }
    fn blend(&mut self, commands: CommandList, mode: RenderBlendMode) {
        use sk::BlendMode as S;
        use swf::BlendMode as B;
        let RenderBlendMode::Builtin(b) = mode else {
            self.failed = true;
            return;
        };
        if b == B::Normal {
            commands.execute(self);
            return;
        }
        let mode = match b {
            B::Add => S::Plus,
            B::Multiply => S::Multiply,
            B::Screen => S::Screen,
            B::Lighten => S::Lighten,
            B::Darken => S::Darken,
            B::Difference => S::Difference,
            B::Alpha => S::DestinationIn,
            B::Erase => S::DestinationOut,
            B::Overlay => S::Overlay,
            B::HardLight => S::HardLight,
            B::Invert => S::Exclusion,
            B::Subtract => S::Difference,
            _ => S::SourceOver,
        };
        if let Some(layer) = self.layer(commands) {
            self.composite(&layer, mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_clips_swfs_and_restores_drawing() {
        let mut renderer = Renderer::new([4, 4]).unwrap();
        let mut c = CommandList::new();
        let left = Matrix::scale(2., 4.);
        let green = Color {
            r: 0,
            g: 255,
            b: 0,
            a: 255,
        };
        c.push_mask();
        c.draw_rect(green, left);
        c.activate_mask();
        c.draw_rect(green, Matrix::scale(4., 4.));
        c.deactivate_mask();
        c.draw_rect(green, left);
        c.pop_mask();
        c.draw_rect(
            Color {
                r: 255,
                g: 0,
                b: 0,
                a: 128,
            },
            Matrix::scale(4., 1.),
        );
        renderer.submit_frame(
            Color {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            c,
            vec![],
        );
        let frame = renderer.capture().unwrap();
        assert_eq!(&frame.rgba[12..16], &[255, 0, 0, 128]);
        assert_eq!(&frame.rgba[16..20], &[0, 255, 0, 255]);
        assert_eq!(&frame.rgba[28..32], &[0; 4]);
    }

    #[test]
    fn bitmap_color_transform_preserves_premultiplication_and_shared_source() {
        let mut image = surface(2, 1).unwrap();
        image.data_mut()[..4].copy_from_slice(&[128, 0, 0, 128]);
        let ct = swf::ColorTransform {
            r_add: -255,
            b_add: 255,
            a_add: 64,
            ..Default::default()
        };
        let result = tint(&image, &ct);
        assert_eq!(result.data(), &[0, 0, 192, 192, 0, 0, 0, 0]);
        assert_eq!(image.data(), &[128, 0, 0, 128, 0, 0, 0, 0]);
    }
}
