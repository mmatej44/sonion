//! The light a picture throws on the walls: its colors, large and soft, behind every page.

use eframe::egui::{
    Color32, ColorImage, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureId,
    TextureOptions, pos2,
};

use super::{
    motion,
    theme::{DISSOLVE, WALL},
};
use crate::images::Images;

pub struct Ambient {
    /// The picture that should light the room.
    wanted: Option<String>,
    /// From the one that lies lowest to the one that is coming in.
    layers: Vec<Layer>,
}

struct Layer {
    /// Without an address it is the light the app starts with.
    url: Option<String>,
    /// How far it has come in.
    amount: f32,
}

impl Default for Ambient {
    fn default() -> Self {
        Self {
            wanted: None,
            layers: vec![Layer {
                url: None,
                amount: 1.0,
            }],
        }
    }
}

impl Ambient {
    /// Turns to this picture as soon as it is there. It should be one that is shown as well, so
    /// it is only fetched once.
    pub fn follow(&mut self, url: &str) {
        if self.wanted.as_deref() != Some(url) {
            self.wanted = Some(url.to_owned());
        }
    }

    pub fn show(&mut self, painter: &Painter, rect: Rect, images: &mut Images) {
        let ctx = painter.ctx();
        painter.rect_filled(rect, 0, WALL);
        if let Some(url) = &self.wanted
            && self.layers.last().and_then(|layer| layer.url.as_ref()) != Some(url)
            && images.glow(ctx, url).is_some()
        {
            let url = Some(url.clone());
            self.layers.push(Layer { url, amount: 0.0 });
        }

        let time = motion::step(ctx);
        let mut covered = 0;
        for (index, layer) in self.layers.iter_mut().enumerate() {
            if layer.amount < 1.0 {
                layer.amount = (layer.amount + time / DISSOLVE).min(1.0);
                ctx.request_repaint();
            }
            let texture = match &layer.url {
                Some(url) => images.glow(ctx, url),
                None => Some(lamp(ctx)),
            };
            if let Some(texture) = texture {
                // Slow at both ends, so the light does not jump.
                let t = layer.amount;
                let opacity = t * t * (3.0 - 2.0 * t);
                let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                painter.image(texture, rect, whole, Color32::WHITE.gamma_multiply(opacity));
            }
            if layer.amount >= 1.0 {
                covered = index;
            }
        }
        self.layers.drain(..covered);
    }
}

/// The light before there is any picture: a lamp somewhere above on the right.
fn lamp(ctx: &Context) -> TextureId {
    const SIZE: [usize; 2] = [48, 32];
    let id = Id::unique("lamp light");
    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture.id();
    }
    #[expect(clippy::cast_precision_loss, reason = "a few pixels")]
    let pixels = (0..SIZE[0] * SIZE[1])
        .map(|index| {
            let x = (index % SIZE[0]) as f32 / (SIZE[0] - 1) as f32;
            let y = (index / SIZE[0]) as f32 / (SIZE[1] - 1) as f32;
            let near = |cx: f32, cy: f32, size: f32| {
                let far = ((x - cx).powi(2) + (y - cy).powi(2) * 0.6) / (size * size);
                (-far).exp()
            };
            let warm = Color32::from_rgb(0x5c, 0x35, 0x14);
            let deep = Color32::from_rgb(0x3a, 0x16, 0x10);
            WALL.lerp_to_gamma(warm, near(0.82, 0.05, 0.5))
                .lerp_to_gamma(deep, 0.7 * near(0.08, 0.85, 0.42))
        })
        .collect();
    let image = ColorImage::new(SIZE, pixels);
    let texture = ctx.load_texture("lamp light", image, TextureOptions::LINEAR);
    let light = texture.id();
    ctx.data_mut(|data| data.insert_temp(id, texture));
    light
}
