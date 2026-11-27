//! Hand-built geometry for items drawn by vanilla "special" renderers
//! (chests, shulker boxes, heads, banners, shields, conduits, decorated pots).
//! Boxes follow vanilla `ModelPart.Cube` vertex and UV layout exactly.

use std::sync::Arc;

use image::RgbaImage;
use serde_json::Value;

use crate::assets::Assets;
use crate::math::{Mat, V3};
use crate::render::{Quad, Shade};

/// Builds one vanilla model cube. Coordinates are in entity pixels; `pose`
/// maps them into the special renderer's space (also in pixels).
#[allow(clippy::too_many_arguments)]
fn cube(
    out: &mut Vec<Quad>,
    tex: &Arc<RgbaImage>,
    tint: [f32; 3],
    uv0: [f32; 2],
    origin: V3,
    dims: V3,
    grow: f32,
    pose: &Mat,
    faces: &[&str],
) {
    let (tw, th) = tex.dimensions();
    let (tw, th) = (tw as f32, th as f32);
    let (x0, y0, z0) = (origin[0] - grow, origin[1] - grow, origin[2] - grow);
    let (x1, y1, z1) = (origin[0] + dims[0] + grow, origin[1] + dims[1] + grow, origin[2] + dims[2] + grow);
    let v7 = [x0, y0, z0];
    let v0 = [x1, y0, z0];
    let v1 = [x1, y1, z0];
    let v2 = [x0, y1, z0];
    let v3 = [x0, y0, z1];
    let v4 = [x1, y0, z1];
    let v5 = [x1, y1, z1];
    let v6 = [x0, y1, z1];
    let (dx, dy, dz) = (dims[0], dims[1], dims[2]);
    let u = uv0[0];
    let v = uv0[1];
    let f4 = u;
    let f5 = u + dz;
    let f6 = u + dz + dx;
    let f7 = u + dz + dx + dx;
    let f8 = u + dz + dx + dz;
    let f9 = u + dz + dx + dz + dx;
    let f10 = v;
    let f11 = v + dz;
    let f12 = v + dz + dy;
    let polys: [(&str, [V3; 4], f32, f32, f32, f32); 6] = [
        ("down", [v4, v3, v7, v0], f5, f10, f6, f11),
        ("up", [v1, v2, v6, v5], f6, f11, f7, f10),
        ("west", [v7, v3, v6, v2], f4, f11, f5, f12),
        ("north", [v0, v7, v2, v1], f5, f11, f6, f12),
        ("east", [v4, v0, v1, v5], f6, f11, f8, f12),
        ("south", [v3, v4, v5, v6], f8, f11, f9, f12),
    ];
    for (name, verts, u1, v1_, u2, v2_) in polys {
        if !faces.is_empty() && !faces.contains(&name) {
            continue;
        }
        // Vanilla remap: [0]=(u2,v1) [1]=(u1,v1) [2]=(u1,v2) [3]=(u2,v2)
        let uv = [[u2 / tw, v1_ / th], [u1 / tw, v1_ / th], [u1 / tw, v2_ / th], [u2 / tw, v2_ / th]];
        let pos = verts.map(|p| pose.apply(p));
        out.push(Quad { pos, uv, tex: tex.clone(), tint, shade: Shade::Auto });
    }
}

/// Vanilla `PartPose`: translate(offset) then rotate Z·Y·X (radians).
fn part(offset: V3, rot: V3) -> Mat {
    Mat::translate(offset)
        .mul(&Mat::rot_z(rot[2].to_degrees()))
        .mul(&Mat::rot_y(rot[1].to_degrees()))
        .mul(&Mat::rot_x(rot[0].to_degrees()))
}

fn px_to_blocks(quads: &mut [Quad]) {
    for q in quads {
        for p in &mut q.pos {
            *p = [p[0] / 16.0, p[1] / 16.0, p[2] / 16.0];
        }
    }
}

fn resource_path(id: &str) -> String {
    id.trim_start_matches("minecraft:").to_string()
}

pub fn dye_color(name: &str) -> [f32; 3] {
    let hex: u32 = match name {
        "white" => 0xF9FFFE,
        "orange" => 0xF9801D,
        "magenta" => 0xC74EBD,
        "light_blue" => 0x3AB3DA,
        "yellow" => 0xFED83D,
        "lime" => 0x80C71F,
        "pink" => 0xF38BAA,
        "gray" => 0x474F52,
        "light_gray" => 0x9D9D97,
        "cyan" => 0x169C9C,
        "purple" => 0x8932B8,
        "blue" => 0x3C44AA,
        "brown" => 0x835432,
        "green" => 0x5E7C16,
        "red" => 0xB02E26,
        "black" => 0x1D1D21,
        _ => 0xFFFFFF,
    };
    rgb(hex)
}

pub fn rgb(hex: u32) -> [f32; 3] {
    [((hex >> 16) & 255) as f32 / 255.0, ((hex >> 8) & 255) as f32 / 255.0, (hex & 255) as f32 / 255.0]
}

/// Returns quads in block units (before the item's `transformation`), or None if unsupported.
pub fn special_quads(assets: &Assets, spec: &Value) -> Option<Vec<Quad>> {
    let kind = spec.get("type")?.as_str()?.trim_start_matches("minecraft:");
    let white = [1.0f32; 3];
    let mut q = Vec::new();
    match kind {
        "chest" => {
            let tex_name = spec.get("texture").and_then(|t| t.as_str()).unwrap_or("minecraft:normal");
            let tex = assets.texture(&format!("entity/chest/{}", resource_path(tex_name)))?;
            let lid = part([0.0, 9.0, 1.0], [0.0; 3]);
            cube(&mut q, &tex, white, [0.0, 19.0], [1.0, 0.0, 1.0], [14.0, 10.0, 14.0], 0.0, &Mat::IDENTITY, &[]);
            cube(&mut q, &tex, white, [0.0, 0.0], [1.0, 0.0, 0.0], [14.0, 5.0, 14.0], 0.0, &lid, &[]);
            cube(&mut q, &tex, white, [0.0, 0.0], [7.0, -2.0, 14.0], [2.0, 4.0, 1.0], 0.0, &lid, &[]);
        }
        "shulker_box" => {
            let tex_name = spec.get("texture").and_then(|t| t.as_str()).unwrap_or("minecraft:shulker");
            let tex = assets.texture(&format!("entity/shulker/{}", resource_path(tex_name)))?;
            let p = part([0.0, 24.0, 0.0], [0.0; 3]);
            cube(&mut q, &tex, white, [0.0, 28.0], [-8.0, -8.0, -8.0], [16.0, 8.0, 16.0], 0.0, &p, &[]);
            cube(&mut q, &tex, white, [0.0, 0.0], [-8.0, -16.0, -8.0], [16.0, 12.0, 16.0], 0.0, &p, &[]);
        }
        "head" => {
            let kind = spec.get("kind").and_then(|k| k.as_str()).unwrap_or("skeleton");
            let default_tex = match kind {
                "skeleton" => "entity/skeleton/skeleton",
                "wither_skeleton" => "entity/skeleton/wither_skeleton",
                "zombie" => "entity/zombie/zombie",
                "creeper" => "entity/creeper/creeper",
                "piglin" => "entity/piglin/piglin",
                "dragon" => "entity/enderdragon/dragon",
                _ => "entity/player/wide/steve",
            };
            let tex_path = spec
                .get("texture")
                .and_then(|t| t.as_str())
                .map(|t| resource_path(t).trim_start_matches("textures/").trim_end_matches(".png").to_string())
                .unwrap_or_else(|| default_tex.to_string());
            let tex = assets.texture(&tex_path)?;
            match kind {
                "dragon" => {
                    // Simplified dragon head: skull, snout, jaw.
                    let s = part([0.0, -0.375 * 16.0, 0.0], [0.0; 3]);
                    let sc = s.mul(&Mat::scale([0.75, 0.75, 0.75]));
                    cube(&mut q, &tex, white, [112.0, 30.0], [-8.0, -8.0, -6.0], [16.0, 16.0, 16.0], 0.0, &sc, &[]);
                    cube(&mut q, &tex, white, [176.0, 44.0], [-6.0, -1.0, -20.0], [12.0, 5.0, 16.0], 0.0, &sc, &[]);
                    cube(&mut q, &tex, white, [176.0, 65.0], [-6.0, 4.0, -20.0], [12.0, 4.0, 16.0], 0.0, &sc, &[]);
                }
                "piglin" => {
                    cube(&mut q, &tex, white, [0.0, 0.0], [-5.0, -8.0, -4.0], [10.0, 8.0, 8.0], 0.0, &Mat::IDENTITY, &[]);
                    cube(&mut q, &tex, white, [31.0, 1.0], [-2.0, -4.0, -5.0], [4.0, 4.0, 1.0], 0.0, &Mat::IDENTITY, &[]);
                }
                _ => {
                    cube(&mut q, &tex, white, [0.0, 0.0], [-4.0, -8.0, -4.0], [8.0, 8.0, 8.0], 0.0, &Mat::IDENTITY, &[]);
                    if matches!(kind, "zombie" | "player") {
                        cube(&mut q, &tex, white, [32.0, 0.0], [-4.0, -8.0, -4.0], [8.0, 8.0, 8.0], 0.25, &Mat::IDENTITY, &[]);
                    }
                }
            }
        }
        "player_head" => {
            let tex = assets.texture("entity/player/wide/steve")?;
            cube(&mut q, &tex, white, [0.0, 0.0], [-4.0, -8.0, -4.0], [8.0, 8.0, 8.0], 0.0, &Mat::IDENTITY, &[]);
            cube(&mut q, &tex, white, [32.0, 0.0], [-4.0, -8.0, -4.0], [8.0, 8.0, 8.0], 0.25, &Mat::IDENTITY, &[]);
        }
        "banner" => {
            let color = spec.get("color").and_then(|c| c.as_str()).unwrap_or("white");
            let pole_tex = assets.texture("entity/banner/banner_base")?;
            let flag_tex = assets.texture("entity/banner/base")?;
            cube(&mut q, &pole_tex, white, [44.0, 0.0], [-1.0, -42.0, -1.0], [2.0, 42.0, 2.0], 0.0, &Mat::IDENTITY, &[]);
            cube(&mut q, &pole_tex, white, [0.0, 42.0], [-10.0, -44.0, -1.0], [20.0, 2.0, 2.0], 0.0, &Mat::IDENTITY, &[]);
            let flag = part([0.0, -44.0, 0.0], [0.0; 3]);
            cube(&mut q, &flag_tex, dye_color(color), [0.0, 0.0], [-10.0, 0.0, -2.0], [20.0, 40.0, 1.0], 0.0, &flag, &[]);
        }
        "shield" => {
            let tex = assets.texture("entity/shield/shield_base_nopattern")?;
            cube(&mut q, &tex, white, [0.0, 0.0], [-6.0, -11.0, -2.0], [12.0, 22.0, 1.0], 0.0, &Mat::IDENTITY, &[]);
            cube(&mut q, &tex, white, [26.0, 0.0], [-1.0, -3.0, -1.0], [2.0, 6.0, 6.0], 0.0, &Mat::IDENTITY, &[]);
        }
        "conduit" => {
            let tex = assets.texture("entity/conduit/base")?;
            cube(&mut q, &tex, white, [0.0, 0.0], [-3.0, -3.0, -3.0], [6.0, 6.0, 6.0], 0.0, &Mat::IDENTITY, &[]);
        }
        "decorated_pot" => {
            let base = assets.texture("entity/decorated_pot/decorated_pot_base")?;
            let side = assets.texture("entity/decorated_pot/decorated_pot_side")?;
            let pi = std::f32::consts::PI;
            let neck = part([0.0, 37.0, 16.0], [pi, 0.0, 0.0]);
            cube(&mut q, &base, white, [0.0, 0.0], [4.0, 17.0, 4.0], [8.0, 3.0, 8.0], -0.1, &neck, &[]);
            cube(&mut q, &base, white, [0.0, 5.0], [5.0, 20.0, 5.0], [6.0, 1.0, 6.0], 0.0, &neck, &[]);
            let top = part([1.0, 16.0, 1.0], [0.0; 3]);
            cube(&mut q, &base, white, [-14.0, 13.0], [0.0, 0.0, 0.0], [14.0, 0.0, 14.0], 0.0, &top, &["up", "down"]);
            let bottom = part([1.0, 0.0, 1.0], [0.0; 3]);
            cube(&mut q, &base, white, [-14.0, 13.0], [0.0, 0.0, 0.0], [14.0, 0.0, 14.0], 0.0, &bottom, &["up", "down"]);
            let sides = [
                part([15.0, 16.0, 1.0], [0.0, 0.0, pi]),
                part([1.0, 16.0, 1.0], [0.0, -pi / 2.0, pi]),
                part([15.0, 16.0, 15.0], [0.0, pi / 2.0, pi]),
                part([1.0, 16.0, 15.0], [pi, 0.0, 0.0]),
            ];
            for s in sides {
                cube(&mut q, &side, white, [1.0, 0.0], [0.0, 0.0, 0.0], [14.0, 16.0, 0.0], 0.0, &s, &["north"]);
            }
        }
        _ => return None,
    }
    px_to_blocks(&mut q);
    Some(q)
}
