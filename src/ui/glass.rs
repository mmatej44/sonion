//! What the graphics card adds to the flat shapes of egui: panes of glass that bend and blur what
//! is behind them, and sheets that hold a whole page while it slides.
//!
//! Both are paint callbacks. Glass copies what was painted so far, so whatever comes before it in
//! the same frame shows through. Without a graphics card that can do this, panes are plain and
//! pages change at once.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Result, anyhow, bail};
use eframe::{
    egui::{
        Color32, Context, CornerRadius, Id, PaintCallback, PaintCallbackInfo, Painter, Rect, Shape,
        Stroke, StrokeKind, Vec2,
        epaint::{RectShape, Shadow},
    },
    egui_glow::{CallbackFn, ShaderVersion},
    glow::{self, HasContext as _, PixelUnpackData},
};

use super::theme::{HAIRLINE, PANE};

/// How many panes can flow into each other.
const PANES: usize = 4;

/// One piece of glass, in points.
#[derive(Clone, Copy, Debug)]
pub struct Pane {
    pub rect: Rect,
    pub radius: f32,
}

impl Pane {
    pub fn new(rect: Rect, radius: f32) -> Self {
        // Something that is still growing has less room for round corners.
        let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
        Self { rect, radius }
    }
}

/// What kind of glass it is. Lengths are in points.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// How soft things behind it are.
    blur: f32,
    /// The part along the rim that is curved, and how far it bends the picture.
    bevel: f32,
    bend: f32,
    /// How much larger things under it look.
    zoom: f32,
    /// How dark the glass is, from 0 to 1, and how much light it adds by itself.
    smoke: f32,
    veil: f32,
    /// The most light that comes through, so that white text on it stays readable.
    limit: f32,
    /// How bright the rim shines.
    rim: f32,
    shadow: f32,
    /// From how far away panes flow into each other.
    merge: f32,
}

impl Look {
    /// The menu on top.
    pub const BAR: Self = Self {
        blur: 7.0,
        bevel: 22.0,
        bend: 28.0,
        zoom: 1.0,
        smoke: 0.0,
        veil: 0.12,
        limit: 0.08,
        rim: 1.4,
        shadow: 0.32,
        merge: 0.0,
    };
    /// Menus, messages and the controls of the player, with small text on them.
    pub const SHEET: Self = Self {
        blur: 14.0,
        bevel: 14.0,
        bend: 12.0,
        zoom: 1.0,
        smoke: 0.55,
        veil: 0.035,
        limit: 0.055,
        rim: 0.8,
        shadow: 0.42,
        merge: 0.0,
    };
    /// The drop that travels from tab to tab.
    pub const DROP: Self = Self {
        blur: 0.0,
        bevel: 14.0,
        bend: 13.0,
        zoom: 1.12,
        smoke: 0.0,
        veil: 0.10,
        limit: 1.0,
        rim: 1.35,
        shadow: 0.24,
        merge: 0.0,
    };

    /// Lets panes flow into each other from this far away.
    pub fn merging(self, merge: f32) -> Self {
        Self { merge, ..self }
    }
}

/// Where a sheet is while it slides.
#[derive(Clone, Copy, Debug)]
pub struct Slide {
    pub sheet: usize,
    /// In points.
    pub offset: Vec2,
    pub zoom: f32,
    pub opacity: f32,
}

impl Slide {
    /// A sheet where it belongs.
    pub fn still(sheet: usize) -> Self {
        Self {
            sheet,
            offset: Vec2::ZERO,
            zoom: 1.0,
            opacity: 1.0,
        }
    }
}

#[derive(Clone)]
struct Handle(Arc<Shared>);

struct Shared {
    /// False once the graphics card refused.
    works: AtomicBool,
    tools: Mutex<Option<Tools>>,
}

/// Gets everything ready on the graphics card.
pub fn install(ctx: &Context, gl: Option<&Arc<glow::Context>>) {
    let tools = gl.and_then(|gl| match Tools::new(gl) {
        Ok(tools) => Some(tools),
        Err(err) => {
            tracing::warn!("no glass: {err:#}");
            None
        }
    });
    let shared = Shared {
        works: AtomicBool::new(tools.is_some()),
        tools: Mutex::new(tools),
    };
    ctx.data_mut(|data| data.insert_temp(Id::NULL, Handle(Arc::new(shared))));
}

/// Whether there is real glass, and pages can slide.
pub fn works(ctx: &Context) -> bool {
    handle(ctx).is_some()
}

fn handle(ctx: &Context) -> Option<Handle> {
    ctx.data(|data| data.get_temp::<Handle>(Id::NULL))
        .filter(|handle| handle.0.works.load(Ordering::Relaxed))
}

/// Paints glass over everything that was painted before. Panes of one call flow into each other
/// where they are close.
pub fn paint(painter: &Painter, panes: &[Pane], look: Look) {
    painter.add(shape(painter.ctx(), panes, look, painter.opacity()));
}

/// Glass as a shape, for places where something else has to be measured first.
pub fn shape(ctx: &Context, panes: &[Pane], look: Look, opacity: f32) -> Shape {
    let Some(first) = panes.first() else {
        return Shape::Noop;
    };
    if opacity <= 0.0 {
        return Shape::Noop;
    }
    if handle(ctx).is_none() {
        return plain(panes, look, opacity);
    }
    let bounds = panes
        .iter()
        .skip(1)
        .fold(first.rect, |all, pane| all.union(pane.rect));
    let panes: Vec<Pane> = panes.iter().copied().take(PANES).collect();
    callback(ctx, bounds.expand(SHADOW), move |tools, gl, info| {
        tools.glass(gl, info, bounds, &panes, look, opacity)
    })
}

/// What a pane looks like when there is no glass.
fn plain(panes: &[Pane], look: Look, opacity: f32) -> Shape {
    let shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(90).gamma_multiply(look.shadow * 2.0 * opacity),
    };
    let fill = if look.limit < 1.0 {
        PANE
    } else {
        Color32::from_white_alpha(36)
    };
    Shape::Vec(
        panes
            .iter()
            .flat_map(|pane| {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a radius"
                )]
                let radius = CornerRadius::same(pane.radius.clamp(0.0, 255.0) as u8);
                let edge = Stroke::new(1.0, HAIRLINE.gamma_multiply(opacity));
                [
                    Shape::from(shadow.as_shape(pane.rect, radius)),
                    Shape::from(RectShape::new(
                        pane.rect,
                        radius,
                        fill.gamma_multiply(opacity),
                        edge,
                        StrokeKind::Inside,
                    )),
                ]
            })
            .collect(),
    )
}

/// From here on, shapes land on a sheet instead of the screen.
pub fn begin(ctx: &Context, sheet: usize) -> Shape {
    callback(ctx, ctx.viewport_rect(), move |tools, gl, info| {
        tools.begin(gl, info, sheet)
    })
}

/// Back to the screen, with sheets on it.
pub fn end(ctx: &Context, slides: Vec<Slide>) -> Shape {
    callback(ctx, ctx.viewport_rect(), move |tools, gl, info| {
        tools.end(gl, info, &slides);
        Ok(())
    })
}

/// Gives the memory of the sheets back.
pub fn put_away(ctx: &Context) -> Shape {
    callback(ctx, ctx.viewport_rect(), move |tools, gl, _| {
        for sheet in &mut tools.sheets {
            if let Some(view) = sheet.take() {
                view.free(gl);
            }
        }
        Ok(())
    })
}

fn callback(
    ctx: &Context,
    rect: Rect,
    draw: impl Fn(&mut Tools, &glow::Context, &PaintCallbackInfo) -> Result<()> + Send + Sync + 'static,
) -> Shape {
    let Some(Handle(shared)) = handle(ctx) else {
        return Shape::Noop;
    };
    let ctx = ctx.clone();
    let paint = CallbackFn::new(move |info, painter| {
        let mut tools = shared.tools.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tools) = tools.as_mut()
            && let Err(err) = draw(tools, painter.gl(), &info)
        {
            tracing::warn!("no more glass: {err:#}");
            shared.works.store(false, Ordering::Relaxed);
            ctx.request_repaint();
        }
    });
    Shape::Callback(PaintCallback {
        rect,
        callback: Arc::new(paint),
    })
}

/// How far the shadow of a pane reaches, in points.
const SHADOW: f32 = 32.0;

struct Tools {
    lines: glow::VertexArray,
    blur: Program,
    glass: Program,
    sheet: Program,
    /// What is behind the glass: as it is, at half and at a quarter of the size.
    behind: Option<View>,
    half: Option<View>,
    soft: [Option<View>; 2],
    sheets: [Option<View>; 2],
    /// Where shapes land now. Nothing means the screen.
    target: Option<glow::Framebuffer>,
}

struct Program {
    id: glow::Program,
    places: HashMap<&'static str, glow::UniformLocation>,
}

/// A picture on the graphics card that can be painted on.
struct View {
    texture: glow::Texture,
    frame: glow::Framebuffer,
    size: [i32; 2],
}

/// A part of the screen in pixels, counted from the lower left like OpenGL does.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    left: i32,
    bottom: i32,
    size: [i32; 2],
}

impl Area {
    /// The pixels that a rectangle touches, as far as they are on the screen.
    fn new(rect: Rect, info: &PaintCallbackInfo) -> Self {
        let scale = info.pixels_per_point;
        let screen = info
            .screen_size_px
            .map(|side| i32::try_from(side).unwrap_or(i32::MAX));
        #[expect(clippy::cast_possible_truncation, reason = "a place on the screen")]
        let pixel = |value: f32, side: usize| (value as i32).clamp(0, screen[side]);
        let left = pixel((rect.left() * scale).floor(), 0);
        let right = pixel((rect.right() * scale).ceil(), 0);
        let top = pixel((rect.top() * scale).floor(), 1);
        let bottom = pixel((rect.bottom() * scale).ceil(), 1);
        Self {
            left,
            bottom: screen[1] - bottom,
            size: [right - left, bottom - top],
        }
    }

    fn is_empty(self) -> bool {
        self.size[0] <= 0 || self.size[1] <= 0
    }

    /// The size at `1 / by`, but at least a pixel.
    fn part(self, by: i32) -> [i32; 2] {
        self.size.map(|side| (side / by).max(1))
    }
}

impl Tools {
    fn new(gl: &glow::Context) -> Result<Self> {
        let version = ShaderVersion::get(gl);
        if !matches!(version, ShaderVersion::Gl140 | ShaderVersion::Es300) {
            bail!("{version:?} is too old");
        }
        let start = version.version_declaration();
        // SAFETY: Only creates things of its own. What it binds is let go of before it returns.
        unsafe {
            let lines = gl.create_vertex_array().map_err(|err| anyhow!(err))?;
            let corners = gl.create_buffer().map_err(|err| anyhow!(err))?;
            gl.bind_vertex_array(Some(lines));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            // One triangle that is larger than the screen.
            let points: Vec<u8> = [-1.0_f32, -1.0, 3.0, -1.0, -1.0, 3.0]
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect();
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &points, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            Ok(Self {
                lines,
                blur: Program::new(gl, start, BLUR, &["u_from", "u_step", "u_part", "u_sigma"])?,
                glass: Program::new(
                    gl,
                    start,
                    GLASS,
                    &[
                        "u_behind",
                        "u_soft",
                        "u_screen",
                        "u_area",
                        "u_part",
                        "u_soft_part",
                        "u_scale",
                        "u_count",
                        "u_panes",
                        "u_radii",
                        "u_merge",
                        "u_blur",
                        "u_bevel",
                        "u_bend",
                        "u_zoom",
                        "u_smoke",
                        "u_veil",
                        "u_limit",
                        "u_rim",
                        "u_shadow",
                        "u_opacity",
                    ],
                )?,
                sheet: Program::new(
                    gl,
                    start,
                    SHEET,
                    &["u_sheet", "u_size", "u_shift", "u_zoom", "u_opacity"],
                )?,
                behind: None,
                half: None,
                soft: [None, None],
                sheets: [None, None],
                target: None,
            })
        }
    }

    fn glass(
        &mut self,
        gl: &glow::Context,
        info: &PaintCallbackInfo,
        bounds: Rect,
        panes: &[Pane],
        look: Look,
        opacity: f32,
    ) -> Result<()> {
        let scale = info.pixels_per_point;
        // The blur needs to know what is around the pane as well.
        let area = Area::new(bounds.expand(3.0 * look.blur + 2.0), info);
        let painted = Area::new(bounds.expand(SHADOW).intersect(info.clip_rect), info);
        if area.is_empty() || painted.is_empty() {
            return Ok(());
        }
        let is_soft = look.blur > 0.0;
        fit(gl, &mut self.behind, area.size)?;
        if is_soft {
            fit(gl, &mut self.half, area.part(2))?;
            for view in &mut self.soft {
                fit(gl, view, area.part(4))?;
            }
        }
        let (Some(behind), [soft, spare]) = (&self.behind, &self.soft) else {
            bail!("no picture to work on");
        };

        // SAFETY: Works on its own textures and on the target egui paints to, which is bound again
        // before it returns. All other state is set again by egui after a callback.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.bind_vertex_array(Some(self.lines));
            gl.active_texture(glow::TEXTURE0);

            // A copy of what is there, and smaller ones to blur.
            let from = [area.left, area.bottom];
            copy(
                gl,
                self.target,
                from,
                area.size,
                behind,
                area.size,
                glow::NEAREST,
            );
            if let (true, Some(half), Some(soft), Some(spare)) = (is_soft, &self.half, soft, spare)
            {
                let (at_half, at_quarter) = (area.part(2), area.part(4));
                let start = [0, 0];
                copy(
                    gl,
                    Some(behind.frame),
                    start,
                    area.size,
                    half,
                    at_half,
                    glow::LINEAR,
                );
                copy(
                    gl,
                    Some(half.frame),
                    start,
                    at_half,
                    soft,
                    at_quarter,
                    glow::LINEAR,
                );
                self.blur.start(gl);
                self.blur.whole(gl, "u_from", 0);
                self.blur
                    .set(gl, "u_sigma", &[(look.blur * scale / 4.0).max(0.5)]);
                self.blur.set(gl, "u_part", &soft.part(at_quarter));
                gl.viewport(0, 0, at_quarter[0], at_quarter[1]);
                let [across, down] = soft.pixel();
                for (from, to, step) in [(soft, spare, [across, 0.0]), (spare, soft, [0.0, down])] {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(to.frame));
                    gl.bind_texture(glow::TEXTURE_2D, Some(from.texture));
                    self.blur.set(gl, "u_step", &step);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }

            gl.bind_framebuffer(glow::FRAMEBUFFER, self.target);
            let [width, height] = info.screen_size_px.map(pixels);
            gl.viewport(0, 0, width, height);
            gl.enable(glow::SCISSOR_TEST);
            let [wide, high] = painted.size;
            gl.scissor(painted.left, painted.bottom, wide, high);
            gl.enable(glow::BLEND);

            let glass = &self.glass;
            glass.start(gl);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, soft.as_ref().map(|soft| soft.texture));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(behind.texture));
            glass.whole(gl, "u_behind", 0);
            glass.whole(gl, "u_soft", 1);
            glass.set(gl, "u_screen", &[length(width), length(height)]);
            let ([left, bottom], [wide, high]) = (from.map(length), area.size.map(length));
            glass.set(gl, "u_area", &[left, bottom, wide, high]);
            glass.set(gl, "u_part", &behind.part(area.size));
            let soft_part = soft
                .as_ref()
                .map_or([1.0; 4], |soft| soft.part(area.part(4)));
            glass.set(gl, "u_soft_part", &soft_part);
            glass.set(gl, "u_scale", &[scale]);
            glass.whole(gl, "u_count", i32::try_from(panes.len())?);
            let mut rects = [0.0; PANES * 4];
            let mut radii = [0.0; PANES];
            for (index, pane) in panes.iter().enumerate() {
                let (center, half) = (pane.rect.center() * scale, pane.rect.size() / 2.0 * scale);
                rects[index * 4..][..4].copy_from_slice(&[center.x, center.y, half.x, half.y]);
                radii[index] = pane.radius * scale;
            }
            glass.set(gl, "u_panes", &rects);
            glass.list(gl, "u_radii", &radii);
            glass.set(gl, "u_merge", &[look.merge * scale]);
            glass.set(gl, "u_blur", &[f32::from(u8::from(is_soft))]);
            glass.set(gl, "u_bevel", &[look.bevel * scale]);
            glass.set(gl, "u_bend", &[look.bend * scale]);
            glass.set(gl, "u_zoom", &[look.zoom]);
            glass.set(gl, "u_smoke", &[look.smoke]);
            glass.set(gl, "u_veil", &[look.veil]);
            glass.set(gl, "u_limit", &[look.limit]);
            glass.set(gl, "u_rim", &[look.rim]);
            glass.set(gl, "u_shadow", &[look.shadow]);
            glass.set(gl, "u_opacity", &[opacity]);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        Ok(())
    }

    fn begin(&mut self, gl: &glow::Context, info: &PaintCallbackInfo, sheet: usize) -> Result<()> {
        let slot = &mut self.sheets[sheet];
        let size = info.screen_size_px.map(pixels);
        if slot.as_ref().is_some_and(|view| view.size != size)
            && let Some(view) = slot.take()
        {
            view.free(gl);
        }
        fit(gl, slot, size)?;
        self.target = slot.as_ref().map(|view| view.frame);
        // SAFETY: Clears a texture of its own. egui sets the area it paints to again.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.target);
            gl.disable(glow::SCISSOR_TEST);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
        Ok(())
    }

    fn end(&mut self, gl: &glow::Context, info: &PaintCallbackInfo, slides: &[Slide]) {
        self.target = None;
        let program = &self.sheet;
        // SAFETY: Goes back to the screen and paints textures of its own on it.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            let [width, height] = info.screen_size_px.map(pixels);
            gl.viewport(0, 0, width, height);
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_vertex_array(Some(self.lines));
            gl.active_texture(glow::TEXTURE0);
            program.start(gl);
            program.whole(gl, "u_sheet", 0);
            for slide in slides {
                let Some(view) = &self.sheets[slide.sheet] else {
                    continue;
                };
                gl.bind_texture(glow::TEXTURE_2D, Some(view.texture));
                program.set(gl, "u_size", &view.size.map(length));
                // On whole pixels, or text would get soft.
                let shift = slide.offset * info.pixels_per_point;
                program.set(gl, "u_shift", &[shift.x.round(), -shift.y.round()]);
                program.set(gl, "u_zoom", &[slide.zoom]);
                program.set(gl, "u_opacity", &[slide.opacity]);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }
}

fn pixels(side: u32) -> i32 {
    i32::try_from(side).unwrap_or(i32::MAX)
}

#[expect(clippy::cast_precision_loss, reason = "a size on the screen")]
fn length(side: i32) -> f32 {
    side as f32
}

/// Makes room for a picture of that size. What is there is kept if it is large enough.
fn fit(gl: &glow::Context, slot: &mut Option<View>, size: [i32; 2]) -> Result<()> {
    if slot
        .as_ref()
        .is_some_and(|view| view.size[0] >= size[0] && view.size[1] >= size[1])
    {
        return Ok(());
    }
    let mut size = size;
    if let Some(old) = slot.take() {
        size = [size[0].max(old.size[0]), size[1].max(old.size[1])];
        old.free(gl);
    }
    *slot = Some(View::new(gl, size)?);
    Ok(())
}

/// Copies the lower left part of a picture into the lower left part of another one.
///
/// # Safety
///
/// Leaves the framebuffer of the target bound.
unsafe fn copy(
    gl: &glow::Context,
    from: Option<glow::Framebuffer>,
    [left, bottom]: [i32; 2],
    [width, height]: [i32; 2],
    to: &View,
    [to_width, to_height]: [i32; 2],
    filter: u32,
) {
    // SAFETY: Both are complete, and the caller knows what is bound afterwards.
    unsafe {
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, from);
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(to.frame));
        gl.blit_framebuffer(
            left,
            bottom,
            left + width,
            bottom + height,
            0,
            0,
            to_width,
            to_height,
            glow::COLOR_BUFFER_BIT,
            filter,
        );
    }
}

impl View {
    fn new(gl: &glow::Context, size: [i32; 2]) -> Result<Self> {
        // SAFETY: Only touches what it creates. The caller binds its target again.
        unsafe {
            let texture = gl.create_texture().map_err(|err| anyhow!(err))?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for (name, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, name, i32::try_from(value)?);
            }
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                i32::try_from(glow::RGBA8)?,
                size[0],
                size[1],
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                PixelUnpackData::Slice(None),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            let frame = gl.create_framebuffer().map_err(|err| anyhow!(err))?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let view = Self {
                texture,
                frame,
                size,
            };
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                view.free(gl);
                bail!("the framebuffer is not complete ({status:#x})");
            }
            Ok(view)
        }
    }

    fn free(self, gl: &glow::Context) {
        // SAFETY: Both belong to this view, which is gone afterwards.
        unsafe {
            gl.delete_framebuffer(self.frame);
            gl.delete_texture(self.texture);
        }
    }

    /// The size of a pixel in texture coordinates.
    fn pixel(&self) -> [f32; 2] {
        self.size.map(|side| 1.0 / length(side))
    }

    /// How much of the texture is in use, and where its last pixels are.
    fn part(&self, used: [i32; 2]) -> [f32; 4] {
        let [across, down] = self.pixel();
        let (width, height) = (length(used[0]), length(used[1]));
        [
            width * across,
            height * down,
            (width - 0.5) * across,
            (height - 0.5) * down,
        ]
    }
}

impl Program {
    fn new(gl: &glow::Context, start: &str, source: &str, names: &[&'static str]) -> Result<Self> {
        // SAFETY: Only touches the shaders and the program it creates.
        unsafe {
            let id = gl.create_program().map_err(|err| anyhow!(err))?;
            let mut shaders = Vec::new();
            for (kind, body) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, source),
            ] {
                let shader = gl.create_shader(kind).map_err(|err| anyhow!(err))?;
                gl.shader_source(shader, &format!("{start}{PRECISION}{body}"));
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    bail!("shader: {}", gl.get_shader_info_log(shader));
                }
                gl.attach_shader(id, shader);
                shaders.push(shader);
            }
            gl.bind_attrib_location(id, 0, "a_corner");
            gl.link_program(id);
            if !gl.get_program_link_status(id) {
                bail!("program: {}", gl.get_program_info_log(id));
            }
            for shader in shaders {
                gl.detach_shader(id, shader);
                gl.delete_shader(shader);
            }
            let places = names
                .iter()
                .filter_map(|name| Some((*name, gl.get_uniform_location(id, name)?)))
                .collect();
            Ok(Self { id, places })
        }
    }

    fn start(&self, gl: &glow::Context) {
        // SAFETY: The program was linked. egui picks its own one again after a callback.
        unsafe { gl.use_program(Some(self.id)) };
    }

    /// Sets a number, or up to four that belong together, or a list of such fours.
    fn set(&self, gl: &glow::Context, name: &str, values: &[f32]) {
        let place = self.places.get(name);
        // SAFETY: The program is in use, and the sizes match what the shaders say.
        unsafe {
            match values {
                [value] => gl.uniform_1_f32(place, *value),
                [x, y] => gl.uniform_2_f32(place, *x, *y),
                _ => gl.uniform_4_f32_slice(place, values),
            }
        }
    }

    fn list(&self, gl: &glow::Context, name: &str, values: &[f32]) {
        // SAFETY: As above.
        unsafe { gl.uniform_1_f32_slice(self.places.get(name), values) };
    }

    fn whole(&self, gl: &glow::Context, name: &str, value: i32) {
        // SAFETY: As above.
        unsafe { gl.uniform_1_i32(self.places.get(name), value) };
    }
}

const PRECISION: &str = "
#ifdef GL_ES
precision highp float;
precision highp int;
#endif
";

const VERTEX: &str = "
in vec2 a_corner;
void main() {
    gl_Position = vec4(a_corner, 0.0, 1.0);
}
";

const BLUR: &str = "
uniform sampler2D u_from;
uniform vec2 u_step;
uniform vec4 u_part;
uniform float u_sigma;
out vec4 color;

void main() {
    vec2 pixel = 1.0 / vec2(textureSize(u_from, 0));
    vec2 at = gl_FragCoord.xy * pixel;
    vec2 low = 0.5 * pixel;
    vec4 sum = texture(u_from, at);
    float weight = 1.0;
    for (int i = 1; i <= 9; i++) {
        float far = float(i);
        float share = exp(-0.5 * far * far / (u_sigma * u_sigma));
        sum += share * texture(u_from, min(at + u_step * far, u_part.zw));
        sum += share * texture(u_from, max(at - u_step * far, low));
        weight += 2.0 * share;
    }
    color = sum / weight;
}
";

const GLASS: &str = "
uniform sampler2D u_behind;
uniform sampler2D u_soft;
uniform vec2 u_screen;
uniform vec4 u_area;
uniform vec4 u_part;
uniform vec4 u_soft_part;
uniform float u_scale;
uniform int u_count;
uniform vec4 u_panes[4];
uniform float u_radii[4];
uniform float u_merge;
uniform float u_blur;
uniform float u_bevel;
uniform float u_bend;
uniform float u_zoom;
uniform float u_smoke;
uniform float u_veil;
uniform float u_limit;
uniform float u_rim;
uniform float u_shadow;
uniform float u_opacity;
out vec4 color;

const vec3 LIGHT = vec3(0.2126, 0.7152, 0.0722);

float pane(vec2 p, vec4 where, float radius) {
    vec2 q = abs(p - where.xy) - where.zw + radius;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - radius;
}

// How far it is to the rim: less than nothing inside the glass. Panes that come close to each
// other flow into one.
float field(vec2 p) {
    float d = 1e5;
    for (int i = 0; i < 4; i++) {
        if (i >= u_count) {
            break;
        }
        float next = pane(p, u_panes[i], u_radii[i]);
        float near = max(u_merge - abs(d - next), 0.0) / max(u_merge, 0.001);
        d = min(d, next) - near * near * u_merge * 0.25;
    }
    return d;
}

// Places on the screen are counted from the top, those in textures from the bottom.
vec2 inside(vec2 p) {
    return (vec2(p.x, u_screen.y - p.y) - u_area.xy) / u_area.zw;
}

vec3 sharp(vec2 p) {
    vec2 at = clamp(inside(p) * u_part.xy, vec2(0.0), u_part.zw);
    return texture(u_behind, at).rgb;
}

// Four reads that together give a smooth picture, even though the source is a small one.
vec3 soft(vec2 p) {
    vec2 size = vec2(textureSize(u_soft, 0));
    vec2 at = inside(p) * u_soft_part.xy * size - 0.5;
    vec2 f = fract(at);
    vec2 base = at - f;
    vec2 w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    vec2 w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    vec2 w3 = f * f * f / 6.0;
    vec2 w2 = 1.0 - w0 - w1 - w3;
    vec2 low = w0 + w1;
    vec2 high = w2 + w3;
    vec2 a = clamp((base + w1 / low - 0.5) / size, vec2(0.0), u_soft_part.zw);
    vec2 b = clamp((base + w3 / high + 1.5) / size, vec2(0.0), u_soft_part.zw);
    return low.y * (low.x * texture(u_soft, a).rgb + high.x * texture(u_soft, vec2(b.x, a.y)).rgb)
        + high.y * (low.x * texture(u_soft, vec2(a.x, b.y)).rgb + high.x * texture(u_soft, b).rgb);
}

vec3 seen(vec2 p, float frost) {
    if (u_blur < 0.5) {
        return sharp(p);
    }
    return mix(sharp(p), soft(p), frost);
}

float noise(vec2 p) {
    return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

void main() {
    vec2 p = vec2(gl_FragCoord.x, u_screen.y - gl_FragCoord.y);
    float d = field(p);
    float cover = clamp(0.5 - d, 0.0, 1.0);

    // Falls a little below the glass.
    float under = max(field(p - vec2(0.0, 5.0 * u_scale)), 0.0) / (13.0 * u_scale);
    float shadow = u_shadow * exp(-under * under) * (1.0 - cover);
    if (cover <= 0.0) {
        color = vec4(0.0, 0.0, 0.0, shadow * u_opacity);
        return;
    }

    vec2 e = vec2(1.0, 0.0);
    vec2 slope = vec2(field(p + e.xy) - field(p - e.xy), field(p + e.yx) - field(p - e.yx));
    vec2 normal = slope / max(length(slope), 1e-4);

    vec4 here = u_panes[0];
    float close = 1e5;
    for (int i = 0; i < 4; i++) {
        if (i >= u_count) {
            break;
        }
        float next = pane(p, u_panes[i], u_radii[i]);
        if (next < close) {
            close = next;
            here = u_panes[i];
        }
    }

    // The rim is round like the edge of a lens, so it bends more the further out it is.
    float rise = clamp(-d / u_bevel, 0.0, 1.0);
    float turn = 1.0 - rise;
    float bend = 1.0 - sqrt(max(1.0 - turn * turn, 0.0));
    vec2 at = here.xy + (p - here.xy) / u_zoom;
    vec2 shift = -normal * bend * u_bend;
    float frost = mix(0.25, 1.0, smoothstep(0.0, 0.75, rise));

    // Colors bend by different amounts.
    float spread = 0.10 * bend;
    vec3 c = vec3(
        seen(at + shift * (1.0 - spread), frost).r,
        seen(at + shift, frost).g,
        seen(at + shift * (1.0 + spread), frost).b
    );

    // Colors get stronger, then everything gets calm enough for text.
    c = max(mix(vec3(dot(c, LIGHT)), c, 1.0 + 0.45 * u_blur), 0.0);
    c = c * (1.0 - u_smoke);
    vec3 beam = pow(c, vec3(2.2));
    float light = dot(beam, LIGHT);
    if (u_limit < 1.0) {
        float held = u_limit * (1.0 - exp(-light / u_limit));
        c = pow(beam * held / max(light, 1e-5), vec3(1.0 / 2.2));
    }
    c += u_veil * (1.0 - c);

    // Light from the upper left runs along the rim and leaves on the other side.
    vec2 lamp = normalize(vec2(-0.5, -0.87));
    float facing = dot(normal, lamp);
    float across = (p.x - here.x) / max(here.z, 1.0);
    float along = 1.0 - 0.45 * clamp(across * sign(facing) * 0.5 + 0.5, 0.0, 1.0);
    float shine = facing > 0.0 ? facing * facing : 0.6 * facing * facing;
    float line = smoothstep(1.6 * u_scale, 0.35 * u_scale, -d);
    c += u_rim * line * (0.10 + 0.52 * shine * along) * (0.65 + 0.7 * c);
    // A wider, weaker reflection inside of it.
    c += u_rim * 0.10 * pow(turn, 3.0) * (0.35 + shine);

    c += (noise(gl_FragCoord.xy) - 0.5) / 255.0;
    color = (vec4(clamp(c, 0.0, 1.0), 1.0) * cover + vec4(0.0, 0.0, 0.0, shadow)) * u_opacity;
}
";

const SHEET: &str = "
uniform sampler2D u_sheet;
uniform vec2 u_size;
uniform vec2 u_shift;
uniform float u_zoom;
uniform float u_opacity;
out vec4 color;

void main() {
    vec2 middle = u_size * 0.5;
    vec2 at = ((gl_FragCoord.xy - middle - u_shift) / u_zoom + middle) / u_size;
    vec2 on = step(vec2(0.0), at) * step(at, vec2(1.0));
    color = texture(u_sheet, at) * u_opacity * on.x * on.y;
}
";

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2};

    use super::*;

    #[test]
    fn areas_stay_on_the_screen() {
        let info = PaintCallbackInfo {
            viewport: Rect::ZERO,
            clip_rect: Rect::EVERYTHING,
            pixels_per_point: 1.5,
            screen_size_px: [1500, 900],
        };
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 40.0));
        let area = Area {
            left: 15,
            bottom: 900 - 90,
            size: [150, 60],
        };
        assert_eq!(Area::new(rect, &info), area);
        assert_eq!(area.part(4), [37, 15]);
        let area = Area::new(Rect::EVERYTHING, &info);
        assert_eq!((area.left, area.bottom, area.size), (0, 0, [1500, 900]));
        let gone = rect.translate(vec2(2000.0, 0.0));
        assert!(Area::new(gone, &info).is_empty());
    }

    #[test]
    fn corners_fit_their_pane() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(40.0, 20.0));
        let pane = Pane::new(rect, 26.0);
        assert!((pane.radius - 10.0).abs() < f32::EPSILON);
    }
}
