//! Vanilla block/item model JSON resolution into renderable quads.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use crate::assets::Assets;
use crate::math::{Mat, V3};
use crate::render::{Display, Layer, Quad, Shade, missing_texture};

pub struct ResolvedModel {
    pub elements: Vec<Value>,
    pub textures: HashMap<String, String>,
    pub gui: Option<Display>,
    pub front_light: Option<bool>,
    pub generated: bool,
}

pub fn resolve(assets: &Assets, model_id: &str) -> Option<ResolvedModel> {
    let mut textures: HashMap<String, String> = HashMap::new();
    let mut elements: Option<Vec<Value>> = None;
    let mut gui: Option<Display> = None;
    let mut front_light: Option<bool> = None;
    let mut generated = false;
    let mut current = model_id.to_string();
    let mut depth = 0;
    let mut found_any = false;

    loop {
        depth += 1;
        if depth > 32 {
            break;
        }
        let bare = current.trim_start_matches("minecraft:");
        if bare == "builtin/generated" {
            generated = true;
            break;
        }
        let Some(json) = assets.model_json(&current) else { break };
        found_any = true;
        if let Some(tex) = json.get("textures").and_then(|t| t.as_object()) {
            for (k, v) in tex {
                let val = match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Object(o) => o.get("sprite").and_then(|s| s.as_str()).map(String::from),
                    _ => None,
                };
                if let Some(val) = val {
                    textures.entry(k.clone()).or_insert(val);
                }
            }
        }
        if elements.is_none() {
            if let Some(e) = json.get("elements").and_then(|e| e.as_array()) {
                elements = Some(e.clone());
            }
        }
        if gui.is_none() {
            if let Some(g) = json.get("display").and_then(|d| d.get("gui")) {
                gui = Some(Display::from_json(g));
            }
        }
        if front_light.is_none() {
            if let Some(l) = json.get("gui_light").and_then(|l| l.as_str()) {
                front_light = Some(l == "front");
            }
        }
        match json.get("parent").and_then(|p| p.as_str()) {
            Some(p) => current = p.to_string(),
            None => break,
        }
    }
    if !found_any {
        return None;
    }
    Some(ResolvedModel { elements: elements.unwrap_or_default(), textures, gui, front_light, generated })
}

impl ResolvedModel {
    /// Resolves `#ref` chains to a texture id.
    pub fn texture_id(&self, reference: &str) -> Option<String> {
        let mut r = reference.to_string();
        for _ in 0..16 {
            match r.strip_prefix('#') {
                Some(key) => r = self.textures.get(key)?.clone(),
                None => return Some(r),
            }
        }
        None
    }

    pub fn particle(&self) -> Option<String> {
        self.texture_id("#particle")
    }

    /// Builds the render layer for this model with an item-level transform.
    pub fn layer(&self, assets: &Assets, tints: &[[f32; 3]], transform: &Mat) -> Layer {
        let tex = |r: &str| -> Arc<image::RgbaImage> {
            self.texture_id(r).and_then(|id| assets.texture(&id)).unwrap_or_else(missing_texture)
        };
        let tint_of = |idx: Option<i64>| -> [f32; 3] {
            match idx {
                Some(i) if i >= 0 => tints.get(i as usize).copied().unwrap_or([1.0; 3]),
                _ => [1.0; 3],
            }
        };
        let mut quads = Vec::new();

        if self.generated {
            // Flat sprite layers, as drawn in the inventory.
            for i in 0..16 {
                let key = format!("layer{i}");
                if !self.textures.contains_key(&key) {
                    if i == 0 {
                        continue;
                    }
                    break;
                }
                let z = 0.5 + i as f32 * 0.001;
                let pos = [[0.0, 1.0, z], [0.0, 0.0, z], [1.0, 0.0, z], [1.0, 1.0, z]];
                let pos = pos.map(|p| transform.apply(p));
                quads.push(Quad {
                    pos,
                    uv: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
                    tex: tex(&format!("#{key}")),
                    tint: tint_of(Some(i)),
                    shade: Shade::Fixed(1.0),
                });
            }
        }

        for el in &self.elements {
            let from = vec3(el.get("from"), [0.0; 3]);
            let to = vec3(el.get("to"), [16.0; 3]);
            let shade_enabled = el.get("shade").and_then(|s| s.as_bool()).unwrap_or(true);
            let shade_override = el.get("shade_direction_override").and_then(|s| s.as_str());
            let rot = element_rotation(el.get("rotation"));
            let Some(faces) = el.get("faces").and_then(|f| f.as_object()) else { continue };
            for (dir, face) in faces {
                let Some(corners) = face_corners(dir, from, to) else { continue };
                let uv = face
                    .get("uv")
                    .and_then(|u| u.as_array())
                    .filter(|a| a.len() == 4)
                    .map(|a| {
                        let g = |i: usize| a[i].as_f64().unwrap_or(0.0) as f32;
                        [g(0), g(1), g(2), g(3)]
                    })
                    .unwrap_or_else(|| auto_uv(dir, from, to));
                let rotation = (face.get("rotation").and_then(|r| r.as_i64()).unwrap_or(0) / 90).rem_euclid(4) as usize;
                // Corner k: 0=(u1,v1) 1=(u1,v2) 2=(u2,v2) 3=(u2,v1); vertex i uses corner (i+rot)%4.
                let tc = [[uv[0], uv[1]], [uv[0], uv[3]], [uv[2], uv[3]], [uv[2], uv[1]]];
                let mut uvs = [[0.0f32; 2]; 4];
                for (i, out) in uvs.iter_mut().enumerate() {
                    let c = tc[(i + rotation) % 4];
                    *out = [c[0] / 16.0, c[1] / 16.0];
                }
                let pos = corners.map(|p| {
                    let p = rot.apply(p);
                    transform.apply([p[0] / 16.0, p[1] / 16.0, p[2] / 16.0])
                });
                let texture_ref = face.get("texture").and_then(|t| t.as_str()).unwrap_or("#missing");
                let shade = if !shade_enabled {
                    Shade::Fixed(1.0)
                } else if let Some(d) = shade_override {
                    Shade::Fixed(direction_shade(d))
                } else {
                    Shade::Auto
                };
                quads.push(Quad {
                    pos,
                    uv: uvs,
                    tex: tex(texture_ref),
                    tint: tint_of(face.get("tintindex").and_then(|t| t.as_i64())),
                    shade,
                });
            }
        }

        let front_light = self.front_light.unwrap_or(self.generated);
        Layer { quads, display: self.gui.unwrap_or_default(), front_light }
    }
}

fn direction_shade(dir: &str) -> f32 {
    match dir {
        "up" => 1.0,
        "down" => 0.5,
        "north" | "south" => 0.8,
        "east" | "west" => 0.6,
        _ => 1.0,
    }
}

fn vec3(v: Option<&Value>, def: V3) -> V3 {
    v.and_then(|a| a.as_array())
        .map(|a| {
            let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
            [g(0), g(1), g(2)]
        })
        .unwrap_or(def)
}

/// Element rotation about an origin (in model pixels), including `rescale`.
fn element_rotation(v: Option<&Value>) -> Mat {
    let Some(r) = v else { return Mat::IDENTITY };
    let origin = vec3(r.get("origin"), [8.0; 3]);
    let angle = r.get("angle").and_then(|a| a.as_f64()).unwrap_or(0.0) as f32;
    let axis = r.get("axis").and_then(|a| a.as_str()).unwrap_or("y");
    let rescale = r.get("rescale").and_then(|a| a.as_bool()).unwrap_or(false);
    let rot = match axis {
        "x" => Mat::rot_x(angle),
        "z" => Mat::rot_z(angle),
        _ => Mat::rot_y(angle),
    };
    let mut m = rot;
    if rescale && angle.abs() > 0.01 {
        let f = 1.0 / angle.to_radians().cos();
        let s = match axis {
            "x" => [1.0, f, f],
            "z" => [f, f, 1.0],
            _ => [f, 1.0, f],
        };
        m = m.mul(&Mat::scale(s));
    }
    Mat::translate(origin).mul(&m).mul(&Mat::translate([-origin[0], -origin[1], -origin[2]]))
}

/// Face corners in vertex order: top-left, bottom-left, bottom-right, top-right
/// as seen when looking at the face from outside.
fn face_corners(dir: &str, f: V3, t: V3) -> Option<[V3; 4]> {
    let (x1, y1, z1, x2, y2, z2) = (f[0], f[1], f[2], t[0], t[1], t[2]);
    Some(match dir {
        "north" => [[x2, y2, z1], [x2, y1, z1], [x1, y1, z1], [x1, y2, z1]],
        "south" => [[x1, y2, z2], [x1, y1, z2], [x2, y1, z2], [x2, y2, z2]],
        "west" => [[x1, y2, z1], [x1, y1, z1], [x1, y1, z2], [x1, y2, z2]],
        "east" => [[x2, y2, z2], [x2, y1, z2], [x2, y1, z1], [x2, y2, z1]],
        "up" => [[x1, y2, z1], [x1, y2, z2], [x2, y2, z2], [x2, y2, z1]],
        "down" => [[x1, y1, z2], [x1, y1, z1], [x2, y1, z1], [x2, y1, z2]],
        _ => return None,
    })
}

fn auto_uv(dir: &str, f: V3, t: V3) -> [f32; 4] {
    let (x1, y1, z1, x2, y2, z2) = (f[0], f[1], f[2], t[0], t[1], t[2]);
    match dir {
        "down" => [x1, 16.0 - z2, x2, 16.0 - z1],
        "up" => [x1, z1, x2, z2],
        "north" => [16.0 - x2, 16.0 - y2, 16.0 - x1, 16.0 - y1],
        "south" => [x1, 16.0 - y2, x2, 16.0 - y1],
        "west" => [z1, 16.0 - y2, z2, 16.0 - y1],
        "east" => [16.0 - z2, 16.0 - y2, 16.0 - z1, 16.0 - y1],
        _ => [0.0, 0.0, 16.0, 16.0],
    }
}
