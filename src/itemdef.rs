//! Turns `assets/minecraft/items/<id>.json` definitions into render layers,
//! choosing the variant the inventory GUI would show.

use serde_json::Value;

use crate::assets::Assets;
use crate::math::{Mat, parse_transformation};
use crate::model;
use crate::render::{Display, Layer, Quad, Shade, missing_texture};
use crate::special;

pub fn item_layers(assets: &Assets, item_id: &str) -> Vec<Layer> {
    let mut layers = Vec::new();
    if let Some(def) = assets.item_definition(item_id) {
        if let Some(node) = def.get("model") {
            walk(assets, node, &Mat::IDENTITY, &mut layers, 0);
        }
    }
    if layers.iter().all(|l| l.quads.is_empty()) {
        layers.clear();
        // Last resort: an item/ or block/ texture with the same name, else missingno.
        let (_, path) = crate::assets::split_id(item_id);
        let tex = assets
            .texture(&format!("item/{path}"))
            .or_else(|| assets.texture(&format!("block/{path}")))
            .unwrap_or_else(missing_texture);
        layers.push(flat_layer(tex, [1.0; 3]));
    }
    layers
}

fn flat_layer(tex: std::sync::Arc<image::RgbaImage>, tint: [f32; 3]) -> Layer {
    let z = 0.5;
    Layer {
        quads: vec![Quad {
            pos: [[0.0, 1.0, z], [0.0, 0.0, z], [1.0, 0.0, z], [1.0, 1.0, z]],
            uv: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            tex,
            tint,
            shade: Shade::Fixed(1.0),
        }],
        display: Display::default(),
        front_light: true,
    }
}

/// A small textured cube, used for special renderers we don't model by hand.
fn cube_layer(tex: std::sync::Arc<image::RgbaImage>, gui: Option<Display>) -> Layer {
    let (a, b) = (0.2f32, 0.8f32);
    let faces: [[[f32; 3]; 4]; 6] = [
        [[a, b, a], [a, b, b], [b, b, b], [b, b, a]], // up
        [[a, a, b], [a, a, a], [b, a, a], [b, a, b]], // down
        [[b, b, a], [b, a, a], [a, a, a], [a, b, a]], // north
        [[a, b, b], [a, a, b], [b, a, b], [b, b, b]], // south
        [[a, b, a], [a, a, a], [a, a, b], [a, b, b]], // west
        [[b, b, b], [b, a, b], [b, a, a], [b, b, a]], // east
    ];
    let quads = faces
        .iter()
        .map(|pos| Quad {
            pos: *pos,
            uv: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            tex: tex.clone(),
            tint: [1.0; 3],
            shade: Shade::Auto,
        })
        .collect();
    let mut display = gui.unwrap_or(Display { rotation: [30.0, 45.0, 0.0], translation: [0.0; 3], scale: [1.0; 3] });
    // Statues and similar templates flip the model upside down; a cube doesn't need that.
    display.rotation[2] = 0.0;
    display.translation = [0.0; 3];
    display.scale = [1.0; 3];
    Layer { quads, display, front_light: false }
}

fn walk(assets: &Assets, node: &Value, parent: &Mat, out: &mut Vec<Layer>, depth: u32) {
    if depth > 16 {
        return;
    }
    let transform = match node.get("transformation") {
        Some(t) => parent.mul(&parse_transformation(t)),
        None => *parent,
    };
    let ty = node.get("type").and_then(|t| t.as_str()).unwrap_or("").trim_start_matches("minecraft:");
    match ty {
        "model" => {
            let Some(id) = node.get("model").and_then(|m| m.as_str()) else { return };
            let tints: Vec<[f32; 3]> = node
                .get("tints")
                .and_then(|t| t.as_array())
                .map(|a| a.iter().map(|t| tint_color(assets, t)).collect())
                .unwrap_or_default();
            if let Some(m) = model::resolve(assets, id) {
                let layer = m.layer(assets, &tints, &transform);
                if layer.quads.is_empty() {
                    if let Some(tex) = m.particle().and_then(|p| assets.texture(&p)) {
                        out.push(flat_layer(tex, [1.0; 3]));
                    }
                } else {
                    out.push(layer);
                }
            }
        }
        "composite" => {
            if let Some(models) = node.get("models").and_then(|m| m.as_array()) {
                for m in models {
                    walk(assets, m, &transform, out, depth + 1);
                }
            }
        }
        "condition" => {
            if let Some(n) = node.get("on_false") {
                walk(assets, n, &transform, out, depth + 1);
            }
        }
        "select" => {
            let property = node.get("property").and_then(|p| p.as_str()).unwrap_or("");
            let cases = node.get("cases").and_then(|c| c.as_array());
            if property.ends_with("display_context") {
                if let Some(case) = cases.and_then(|cs| {
                    cs.iter().find(|c| when_matches(c.get("when"), "gui"))
                }) {
                    if let Some(m) = case.get("model") {
                        walk(assets, m, &transform, out, depth + 1);
                        return;
                    }
                }
            }
            if let Some(f) = node.get("fallback") {
                walk(assets, f, &transform, out, depth + 1);
            } else if let Some(m) = cases.and_then(|c| c.first()).and_then(|c| c.get("model")) {
                walk(assets, m, &transform, out, depth + 1);
            }
        }
        "range_dispatch" => {
            if let Some(f) = node.get("fallback") {
                walk(assets, f, &transform, out, depth + 1);
            } else if let Some(m) = node
                .get("entries")
                .and_then(|e| e.as_array())
                .and_then(|e| e.first())
                .and_then(|e| e.get("model"))
            {
                walk(assets, m, &transform, out, depth + 1);
            }
        }
        "special" => {
            let base = node.get("base").and_then(|b| b.as_str());
            let base_model = base.and_then(|b| model::resolve(assets, b));
            let spec = node.get("model").cloned().unwrap_or(Value::Null);
            if let Some(quads) = special::special_quads(assets, &spec) {
                let quads = quads
                    .into_iter()
                    .map(|mut q| {
                        q.pos = q.pos.map(|p| transform.apply(p));
                        q
                    })
                    .collect();
                let (display, front_light) = base_model
                    .as_ref()
                    .map(|m| (m.gui.unwrap_or_default(), m.front_light.unwrap_or(false)))
                    .unwrap_or_default();
                out.push(Layer { quads, display, front_light });
            } else if let Some(m) = base_model {
                let layer = m.layer(assets, &[], &Mat::IDENTITY);
                if !layer.quads.is_empty() {
                    out.push(layer);
                } else if let Some(tex) = m.particle().and_then(|p| assets.texture(&p)) {
                    out.push(cube_layer(tex, m.gui));
                }
            }
        }
        _ => {}
    }
}

fn when_matches(when: Option<&Value>, wanted: &str) -> bool {
    match when {
        Some(Value::String(s)) => s == wanted,
        Some(Value::Array(a)) => a.iter().any(|v| v.as_str() == Some(wanted)),
        _ => false,
    }
}

fn argb_to_rgb(v: i64) -> [f32; 3] {
    special::rgb((v as u32) & 0xFF_FFFF)
}

fn tint_color(assets: &Assets, t: &Value) -> [f32; 3] {
    let ty = t.get("type").and_then(|x| x.as_str()).unwrap_or("").trim_start_matches("minecraft:");
    let from_value = |key: &str| -> Option<[f32; 3]> {
        match t.get(key)? {
            Value::Number(n) => n.as_i64().map(argb_to_rgb),
            Value::Array(a) if a.len() >= 3 => {
                let g = |i: usize| a[i].as_f64().unwrap_or(1.0) as f32;
                Some([g(0), g(1), g(2)])
            }
            _ => None,
        }
    };
    match ty {
        "constant" => from_value("value").unwrap_or([1.0; 3]),
        "grass" => {
            let temp = t.get("temperature").and_then(|x| x.as_f64()).unwrap_or(0.5).clamp(0.0, 1.0);
            let down = t.get("downfall").and_then(|x| x.as_f64()).unwrap_or(1.0).clamp(0.0, 1.0) * temp;
            assets
                .texture("colormap/grass")
                .map(|map| {
                    let x = ((1.0 - temp) * 255.0) as u32;
                    let y = ((1.0 - down) * 255.0) as u32;
                    let (w, h) = map.dimensions();
                    let p = map.get_pixel(x.min(w - 1), y.min(h - 1));
                    [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]
                })
                .unwrap_or([0.49, 0.74, 0.42])
        }
        _ => from_value("default").or_else(|| from_value("value")).unwrap_or([1.0; 3]),
    }
}
