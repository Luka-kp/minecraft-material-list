//! Reads Litematica `.litematic` schematics and computes the material list
//! the way Litematica's material list does (blocks → items, entities → items).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, bail};
use fastnbt::Value;

use crate::assets::Assets;

pub struct Schematic {
    pub name: String,
    pub counts: HashMap<String, u64>,
}

pub fn load(path: &Path, assets: Option<&Assets>) -> Result<Schematic> {
    let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let mut data = Vec::new();
    if raw.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(raw.as_slice()).read_to_end(&mut data).context("decompressing schematic")?;
    } else {
        data = raw;
    }
    let root: Value = fastnbt::from_bytes(&data).context("parsing schematic NBT")?;
    let Value::Compound(root) = root else { bail!("schematic root is not a compound") };

    let name = match root.get("Metadata") {
        Some(Value::Compound(m)) => match m.get("Name") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => file_stem(path),
        },
        _ => file_stem(path),
    };

    let Some(Value::Compound(regions)) = root.get("Regions") else { bail!("schematic has no Regions") };
    let has_item = |id: &str| assets.map(|a| a.has_item(id)).unwrap_or(true);

    let mut counts: HashMap<String, u64> = HashMap::new();
    for region in regions.values() {
        let Value::Compound(region) = region else { continue };
        let size = read_pos(region.get("Size"));
        let volume = (size[0].unsigned_abs() as u64) * (size[1].unsigned_abs() as u64) * (size[2].unsigned_abs() as u64);

        let palette: Vec<(String, HashMap<String, String>)> = match region.get("BlockStatePalette") {
            Some(Value::List(list)) => list
                .iter()
                .map(|e| {
                    let Value::Compound(c) = e else { return ("minecraft:air".to_string(), HashMap::new()) };
                    let name = match c.get("Name") {
                        Some(Value::String(s)) => s.clone(),
                        _ => "minecraft:air".to_string(),
                    };
                    let mut props = HashMap::new();
                    if let Some(Value::Compound(p)) = c.get("Properties") {
                        for (k, v) in p {
                            if let Value::String(s) = v {
                                props.insert(k.clone(), s.clone());
                            }
                        }
                    }
                    (name, props)
                })
                .collect(),
            _ => Vec::new(),
        };
        if palette.is_empty() {
            continue;
        }

        let longs: Vec<i64> = match region.get("BlockStates") {
            Some(Value::LongArray(a)) => a.iter().copied().collect(),
            _ => Vec::new(),
        };
        let bits = bits_for(palette.len());
        let mask: u64 = (1u64 << bits) - 1;
        let mut per_state = vec![0u64; palette.len()];
        for index in 0..volume {
            let start = index * bits as u64;
            let start_long = (start >> 6) as usize;
            let end_long = (((index + 1) * bits as u64 - 1) >> 6) as usize;
            let offset = (start & 63) as u32;
            let Some(&first) = longs.get(start_long) else { break };
            let value = if start_long == end_long {
                ((first as u64) >> offset) & mask
            } else {
                let second = longs.get(end_long).copied().unwrap_or(0) as u64;
                (((first as u64) >> offset) | (second << (64 - offset))) & mask
            };
            if let Some(slot) = per_state.get_mut(value as usize) {
                *slot += 1;
            }
        }

        for (state_idx, n) in per_state.iter().enumerate() {
            if *n == 0 {
                continue;
            }
            let (block, props) = &palette[state_idx];
            if std::env::var_os("MCML_DEBUG").is_some() {
                eprintln!("{n:>6} {block} {props:?}");
            }
            for (item, mult) in block_to_items(block, props, &has_item) {
                *counts.entry(item).or_default() += n * mult;
            }
            // A waterlogged block needs a water bucket poured into it.
            if props.get("waterlogged").map(String::as_str) == Some("true") {
                *counts.entry("minecraft:water_bucket".to_string()).or_default() += n;
            }
        }

        if let Some(Value::List(entities)) = region.get("Entities") {
            for e in entities {
                let Value::Compound(e) = e else { continue };
                let Some(Value::String(id)) = e.get("id") else { continue };
                if let Some(item) = entity_to_item(id, &has_item) {
                    *counts.entry(item).or_default() += 1;
                }
            }
        }
    }
    Ok(Schematic { name, counts })
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

fn read_pos(v: Option<&Value>) -> [i32; 3] {
    let Some(Value::Compound(c)) = v else { return [0; 3] };
    let g = |k: &str| match c.get(k) {
        Some(Value::Int(i)) => *i,
        _ => 0,
    };
    [g("x"), g("y"), g("z")]
}

fn bits_for(palette_len: usize) -> u32 {
    let n = palette_len.saturating_sub(1) as u32;
    (32 - n.leading_zeros()).max(2)
}

/// Maps a block state to the item(s) needed to place it, with a multiplier.
pub fn block_to_items(
    block: &str,
    props: &HashMap<String, String>,
    has_item: &dyn Fn(&str) -> bool,
) -> Vec<(String, u64)> {
    let id = block.trim_start_matches("minecraft:");
    let p = |k: &str| props.get(k).map(String::as_str);
    let num = |k: &str| p(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(1);
    let mc = |s: &str| format!("minecraft:{s}");

    // Blocks that never need an item.
    const NOTHING: &[&str] = &[
        "air", "cave_air", "void_air", "structure_void", "moving_piston", "piston_head", "fire", "soul_fire",
        "nether_portal", "end_portal", "end_gateway", "frosted_ice", "light", "barrier",
    ];
    if NOTHING.contains(&id) {
        return vec![];
    }
    // Upper halves of two-block-tall things and the head of beds.
    if p("half") == Some("upper") || (id.ends_with("_bed") && p("part") == Some("head")) {
        return vec![];
    }

    let single = |s: &str| vec![(mc(s), 1)];
    match id {
        "water" | "bubble_column" => {
            return if id == "bubble_column" || p("level") == Some("0") { single("water_bucket") } else { vec![] };
        }
        "lava" => return if p("level") == Some("0") { single("lava_bucket") } else { vec![] },
        "powder_snow" => return single("powder_snow_bucket"),
        "redstone_wire" => return single("redstone"),
        "tripwire" => return single("string"),
        "cocoa" => return single("cocoa_beans"),
        "carrots" => return single("carrot"),
        "potatoes" => return single("potato"),
        "beetroots" => return single("beetroot_seeds"),
        "wheat" => return single("wheat_seeds"),
        "melon_stem" | "attached_melon_stem" => return single("melon_seeds"),
        "pumpkin_stem" | "attached_pumpkin_stem" => return single("pumpkin_seeds"),
        "torchflower_crop" => return single("torchflower_seeds"),
        "pitcher_crop" => return single("pitcher_pod"),
        "sweet_berry_bush" => return single("sweet_berries"),
        "cave_vines" | "cave_vines_plant" => return single("glow_berries"),
        "kelp_plant" => return single("kelp"),
        "twisting_vines_plant" => return single("twisting_vines"),
        "weeping_vines_plant" => return single("weeping_vines"),
        "bamboo_sapling" => return single("bamboo"),
        "big_dripleaf_stem" => return single("big_dripleaf"),
        "tall_seagrass" => return single("seagrass"),
        "farmland" | "dirt_path" => return single("dirt"),
        "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" => return single("cauldron"),
        "snow" => return vec![(mc("snow"), num("layers"))],
        "sea_pickle" => return vec![(mc("sea_pickle"), num("pickles"))],
        "turtle_egg" => return vec![(mc("turtle_egg"), num("eggs"))],
        "pink_petals" | "wildflowers" => return vec![(mc(id), num("flower_amount"))],
        "leaf_litter" => return vec![(mc(id), num("segment_amount"))],
        _ => {}
    }
    if id.ends_with("candle") && props.contains_key("candles") {
        return vec![(mc(id), num("candles"))];
    }
    if id.ends_with("_candle_cake") || id == "candle_cake" {
        let candle = id.trim_end_matches("_cake");
        return vec![(mc("cake"), 1), (mc(candle), 1)];
    }
    if id.ends_with("_slab") && p("type") == Some("double") {
        return vec![(mc(id), 2)];
    }
    if let Some(plant) = id.strip_prefix("potted_") {
        let plant = match plant {
            "azalea_bush" => "azalea",
            "flowering_azalea_bush" => "flowering_azalea",
            other => other,
        };
        let mut v = vec![(mc("flower_pot"), 1)];
        if has_item(&mc(plant)) {
            v.push((mc(plant), 1));
        }
        return v;
    }
    if id.contains("_wall_") || id.starts_with("wall_") {
        let standing = id.replacen("_wall_", "_", 1);
        let standing = standing.strip_prefix("wall_").map(String::from).unwrap_or(standing);
        if has_item(&mc(&standing)) {
            return vec![(mc(&standing), 1)];
        }
    }
    if has_item(&mc(id)) {
        return single(id);
    }
    if let Some(base) = id.strip_suffix("_plant") {
        if has_item(&mc(base)) {
            return single(base);
        }
    }
    // Non-vanilla namespace: trust that the block id is also an item id.
    if !block.starts_with("minecraft:") && block.contains(':') {
        return vec![(block.to_string(), 1)];
    }
    vec![]
}

pub fn entity_to_item(id: &str, has_item: &dyn Fn(&str) -> bool) -> Option<String> {
    let bare = id.trim_start_matches("minecraft:");
    const SKIP: &[&str] = &[
        "item", "experience_orb", "falling_block", "marker", "text_display", "block_display", "item_display",
        "interaction", "area_effect_cloud", "lightning_bolt", "tnt", "player", "fishing_bobber",
    ];
    if SKIP.contains(&bare) || bare.ends_with("arrow") || bare.ends_with("fireball") {
        return None;
    }
    let mapped = match bare {
        "leash_knot" => "lead".to_string(),
        "glow_item_frame" | "item_frame" | "painting" | "armor_stand" | "end_crystal" => bare.to_string(),
        "chest_minecart" | "hopper_minecart" | "tnt_minecart" | "furnace_minecart" | "minecart" => bare.to_string(),
        "command_block_minecart" => "command_block_minecart".to_string(),
        _ => {
            if has_item(&format!("minecraft:{bare}")) {
                bare.to_string()
            } else {
                format!("{bare}_spawn_egg")
            }
        }
    };
    let full = format!("minecraft:{mapped}");
    has_item(&full).then_some(full)
}
