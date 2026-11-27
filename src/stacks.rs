//! Max stack sizes and the "stacks / shulker boxes / double chests" maths.

pub fn max_stack(item_id: &str) -> u64 {
    let id = item_id.trim_start_matches("minecraft:");
    const SIXTEEN_EXACT: &[&str] = &[
        "ender_pearl", "snowball", "egg", "blue_egg", "brown_egg", "bucket", "armor_stand", "honey_bottle",
        "written_book",
    ];
    const ONE_EXACT: &[&str] = &[
        "elytra", "shield", "bow", "crossbow", "trident", "mace", "fishing_rod", "carrot_on_a_stick",
        "warped_fungus_on_a_stick", "flint_and_steel", "shears", "brush", "spyglass", "potion", "splash_potion",
        "lingering_potion", "suspicious_stew", "mushroom_stew", "beetroot_soup", "rabbit_stew", "minecart",
        "saddle", "wolf_armor", "totem_of_undying", "enchanted_book", "writable_book", "knowledge_book",
        "debug_stick", "cake", "bundle", "goat_horn", "turtle_helmet", "shulker_box", "milk_bucket",
        "command_block_minecart", "heavy_core_placeholder", "ominous_trial_key_placeholder",
    ];
    if SIXTEEN_EXACT.contains(&id)
        || id.ends_with("_sign")
        || id.ends_with("_hanging_sign")
        || (id.ends_with("_banner") && !id.ends_with("_banner_pattern"))
    {
        return 16;
    }
    const ONE_SUFFIX: &[&str] = &[
        "_sword", "_pickaxe", "_axe", "_shovel", "_hoe", "_spear", "_helmet", "_chestplate", "_leggings", "_boots",
        "_horse_armor", "_nautilus_armor", "_boat", "_raft", "_minecart", "_bed", "_shulker_box", "_bundle",
        "_harness", "_banner_pattern",
    ];
    if ONE_EXACT.contains(&id)
        || ONE_SUFFIX.iter().any(|s| id.ends_with(s))
        || id.starts_with("music_disc_")
        || (id.ends_with("_bucket") && id != "bucket")
    {
        return 1;
    }
    64
}

/// Shulker box = 27 slots; double chest = 54 slots.
pub const SHULKER_SLOTS: u64 = 27;
pub const DOUBLE_CHEST_SLOTS: u64 = 54;

pub fn stacks_text(count: u64, stack: u64) -> String {
    if count == 0 {
        return "0".into();
    }
    if stack == 1 {
        return format!("{} (unstackable)", group(count));
    }
    let full = count / stack;
    let rest = count % stack;
    match (full, rest) {
        (0, r) => format!("{r}"),
        (f, 0) => format!("{} {}", group(f), plural(f, "stack", "stacks")),
        (f, r) => format!("{} {} + {r}", group(f), plural(f, "stack", "stacks")),
    }
}

pub fn slots(count: u64, stack: u64) -> u64 {
    count.div_ceil(stack.max(1))
}

pub fn shulkers(count: u64, stack: u64) -> f64 {
    count as f64 / (stack.max(1) * SHULKER_SLOTS) as f64
}

pub fn double_chests(count: u64, stack: u64) -> f64 {
    count as f64 / (stack.max(1) * DOUBLE_CHEST_SLOTS) as f64
}

pub fn fmt_boxes(v: f64) -> String {
    if v == 0.0 {
        "0".into()
    } else if v < 0.01 {
        "<0.01".into()
    } else if v < 10.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.1}")
    }
}

fn plural<'a>(n: u64, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// 12345 → "12,345"
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Compact count for inventory-slot badges: 999, 1.8k, 12k.
pub fn compact(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 10_000 {
        let s = format!("{:.1}k", n as f64 / 1000.0);
        s.replace(".0k", "k")
    } else if n < 1_000_000 {
        format!("{}k", n / 1000)
    } else {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_sizes() {
        assert_eq!(max_stack("minecraft:water_bucket"), 1);
        assert_eq!(max_stack("minecraft:bucket"), 16);
        assert_eq!(max_stack("minecraft:armor_stand"), 16);
        assert_eq!(max_stack("minecraft:oak_sign"), 16);
        assert_eq!(max_stack("minecraft:white_banner"), 16);
        assert_eq!(max_stack("minecraft:red_bed"), 1);
        assert_eq!(max_stack("minecraft:snow_golem_spawn_egg"), 64);
        assert_eq!(max_stack("minecraft:smooth_stone_slab"), 64);
        assert_eq!(max_stack("minecraft:white_shulker_box"), 1);
    }

    #[test]
    fn texts() {
        assert_eq!(stacks_text(1807, 64), "28 stacks + 15");
        assert_eq!(stacks_text(64, 64), "1 stack");
        assert_eq!(stacks_text(9, 64), "9");
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(compact(1807), "1.8k");
        assert_eq!(compact(1000), "1k");
    }
}
