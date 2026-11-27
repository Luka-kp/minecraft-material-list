//! Software rasterizer that renders item models the way the inventory GUI does.

use std::sync::Arc;

use image::{Rgba, RgbaImage};

use crate::math::{Mat, V3, cross, normalize, sub};

#[derive(Clone, Copy, Debug)]
pub enum Shade {
    /// Inventory-style shading from the face normal.
    Auto,
    Fixed(f32),
}

#[derive(Clone)]
pub struct Quad {
    /// Corners in block units (0..1 is one block), any winding.
    pub pos: [V3; 4],
    /// Normalized texture coordinates per corner.
    pub uv: [[f32; 2]; 4],
    pub tex: Arc<RgbaImage>,
    pub tint: [f32; 3],
    pub shade: Shade,
}

/// The GUI display transform of a model (`display.gui`).
#[derive(Clone, Copy, Debug)]
pub struct Display {
    pub rotation: V3,
    pub translation: V3,
    pub scale: V3,
}

impl Default for Display {
    fn default() -> Self {
        Self { rotation: [0.0; 3], translation: [0.0; 3], scale: [1.0; 3] }
    }
}

impl Display {
    pub fn from_json(v: &serde_json::Value) -> Self {
        let get = |k: &str, def: f32| -> V3 {
            v.get(k)
                .and_then(|a| a.as_array())
                .map(|a| {
                    let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(def as f64) as f32;
                    [g(0), g(1), g(2)]
                })
                .unwrap_or([def; 3])
        };
        Self { rotation: get("rotation", 0.0), translation: get("translation", 0.0), scale: get("scale", 1.0) }
    }

    /// Matrix from centered block units to GUI pixels (+y up, +z toward the viewer).
    pub fn matrix(&self) -> Mat {
        let t = [
            self.translation[0].clamp(-80.0, 80.0),
            self.translation[1].clamp(-80.0, 80.0),
            self.translation[2].clamp(-80.0, 80.0),
        ];
        Mat::translate(t)
            .mul(&Mat::rot_x(self.rotation[0]))
            .mul(&Mat::rot_y(self.rotation[1]))
            .mul(&Mat::rot_z(self.rotation[2]))
            .mul(&Mat::scale([self.scale[0] * 16.0, self.scale[1] * 16.0, self.scale[2] * 16.0]))
            .mul(&Mat::translate([-0.5, -0.5, -0.5]))
    }
}

/// One renderable piece of an item: quads sharing a display transform.
pub struct Layer {
    pub quads: Vec<Quad>,
    pub display: Display,
    /// `gui_light: front` — flat items are drawn without directional shading.
    pub front_light: bool,
}

pub fn missing_texture() -> Arc<RgbaImage> {
    let mut img = RgbaImage::new(16, 16);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let magenta = (x < 8) ^ (y < 8);
        *p = if magenta { Rgba([248, 0, 248, 255]) } else { Rgba([0, 0, 0, 255]) };
    }
    Arc::new(img)
}

fn auto_shade(n: V3) -> f32 {
    // Blend of vanilla per-direction shade: up 1.0, down 0.5, N/S 0.8, E/W 0.6.
    let up_down = if n[1] >= 0.0 { 1.0 } else { 0.5 };
    (n[0] * n[0] * 0.6 + n[1] * n[1] * up_down + n[2] * n[2] * 0.8).clamp(0.0, 1.0)
}

struct Tri {
    p: [[f32; 3]; 3],
    uv: [[f32; 2]; 3],
    tex: Arc<RgbaImage>,
    color: [f32; 3],
    translucent: bool,
    depth: f32,
}

/// Renders the layers into a `size`×`size` RGBA image (straight alpha).
pub fn render(layers: &[Layer], size: u32) -> RgbaImage {
    const SS: u32 = 3; // supersampling factor per axis
    let n = size * SS;
    let k = n as f32 / 16.0; // GUI pixels → buffer pixels

    let mut tris: Vec<Tri> = Vec::new();
    for layer in layers {
        let m = layer.display.matrix();
        for q in &layer.quads {
            let shade = if layer.front_light {
                1.0
            } else {
                match q.shade {
                    Shade::Fixed(s) => s,
                    Shade::Auto => {
                        let nrm = normalize(cross(sub(q.pos[1], q.pos[0]), sub(q.pos[2], q.pos[0])));
                        let nrm2 = normalize(cross(sub(q.pos[2], q.pos[0]), sub(q.pos[3], q.pos[0])));
                        let nrm = if nrm == [0.0; 3] { nrm2 } else { nrm };
                        auto_shade(nrm)
                    }
                }
            };
            let color = [q.tint[0] * shade, q.tint[1] * shade, q.tint[2] * shade];
            let s: Vec<[f32; 3]> = q
                .pos
                .iter()
                .map(|&p| {
                    let v = m.apply(p);
                    [(8.0 + v[0]) * k, (8.0 - v[1]) * k, v[2]]
                })
                .collect();
            let translucent = texture_is_translucent(&q.tex);
            for idx in [[0usize, 1, 2], [0, 2, 3]] {
                let p = [s[idx[0]], s[idx[1]], s[idx[2]]];
                let depth = (p[0][2] + p[1][2] + p[2][2]) / 3.0;
                tris.push(Tri {
                    p,
                    uv: [q.uv[idx[0]], q.uv[idx[1]], q.uv[idx[2]]],
                    tex: q.tex.clone(),
                    color,
                    translucent,
                    depth,
                });
            }
        }
    }

    // Opaque first, then translucent back-to-front.
    tris.sort_by(|a, b| {
        a.translucent
            .cmp(&b.translucent)
            .then(if a.translucent { a.depth.partial_cmp(&b.depth).unwrap() } else { std::cmp::Ordering::Equal })
    });

    let mut color = vec![[0.0f32; 4]; (n * n) as usize];
    let mut zbuf = vec![f32::NEG_INFINITY; (n * n) as usize];

    for t in &tris {
        raster_tri(t, n, &mut color, &mut zbuf);
    }

    // Downsample with a box filter (premultiplied average).
    let mut out = RgbaImage::new(size, size);
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let c = color[((y * SS + sy) * n + x * SS + sx) as usize];
                    acc[0] += c[0] * c[3];
                    acc[1] += c[1] * c[3];
                    acc[2] += c[2] * c[3];
                    acc[3] += c[3];
                }
            }
            let a = acc[3] / (SS * SS) as f32;
            let px = if acc[3] > 0.0 {
                [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], a]
            } else {
                [0.0; 4]
            };
            out.put_pixel(
                x,
                y,
                Rgba([
                    (px[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (px[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (px[2] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (px[3] * 255.0).round().clamp(0.0, 255.0) as u8,
                ]),
            );
        }
    }
    out
}

fn texture_is_translucent(tex: &RgbaImage) -> bool {
    tex.pixels().any(|p| p[3] > 20 && p[3] < 235)
}

fn raster_tri(t: &Tri, n: u32, color: &mut [[f32; 4]], zbuf: &mut [f32]) {
    let [a, b, c] = t.p;
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-7 {
        return;
    }
    let min_x = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
    let max_x = a[0].max(b[0]).max(c[0]).ceil().min(n as f32 - 1.0) as i32;
    let min_y = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
    let max_y = a[1].max(b[1]).max(c[1]).ceil().min(n as f32 - 1.0) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }
    let (tw, th) = t.tex.dimensions();
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) / area;
            let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) / area;
            let w2 = 1.0 - w0 - w1;
            const E: f32 = -1e-4;
            if w0 < E || w1 < E || w2 < E {
                continue;
            }
            let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
            let idx = (y as u32 * n + x as u32) as usize;
            if z < zbuf[idx] - 1e-4 {
                continue;
            }
            let u = w0 * t.uv[0][0] + w1 * t.uv[1][0] + w2 * t.uv[2][0];
            let v = w0 * t.uv[0][1] + w1 * t.uv[1][1] + w2 * t.uv[2][1];
            let tx = ((u * tw as f32).floor() as i64).clamp(0, tw as i64 - 1) as u32;
            let ty = ((v * th as f32).floor() as i64).clamp(0, th as i64 - 1) as u32;
            let p = t.tex.get_pixel(tx, ty);
            let alpha = p[3] as f32 / 255.0;
            if alpha < 0.1 {
                continue;
            }
            let src = [
                p[0] as f32 / 255.0 * t.color[0],
                p[1] as f32 / 255.0 * t.color[1],
                p[2] as f32 / 255.0 * t.color[2],
            ];
            let dst = &mut color[idx];
            if t.translucent && alpha < 0.99 {
                let out_a = alpha + dst[3] * (1.0 - alpha);
                for i in 0..3 {
                    dst[i] = if out_a > 0.0 {
                        (src[i] * alpha + dst[i] * dst[3] * (1.0 - alpha)) / out_a
                    } else {
                        0.0
                    };
                }
                dst[3] = out_a;
            } else {
                *dst = [src[0], src[1], src[2], 1.0];
            }
            zbuf[idx] = z;
        }
    }
}
