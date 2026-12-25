//! What a document has to satisfy before anything evaluates it.
//!
//! The FlatBuffers verifier proves that every offset is in bounds; it says
//! nothing about values. A `.kvk` can come from anywhere, and a few damaged
//! bytes used to be enough to crash or freeze the app that opened it. This
//! runs once, at load, so the code that runs every frame can rely on it.

use std::collections::{HashMap, HashSet};

use super::generated::kineto as k;
use super::{Document, LoadError};

include!(concat!(env!("OUT_DIR"), "/float_walk.rs"));

/// The exporter writes 1e9 for "no maximum", so the limit sits above it.
const MAX_MAGNITUDE: f32 = 1e12;
/// Groups inside groups. Each level can cost a full-size layer.
const MAX_GROUP_DEPTH: usize = 64;
/// Child entries over all groups, as a multiple of the number of nodes. Every
/// node has one parent in a real document.
const MAX_CHILD_ENTRIES_PER_NODE: usize = 4;
/// Draws one frame may take once every mask is drawn as artwork and as a mask.
const MAX_DRAWS: u64 = 200_000;
/// Bytes of decoded pixels in one image, and in all of them together.
const MAX_IMAGE_BYTES: u64 = 256 << 20;
const MAX_IMAGES_BYTES: u64 = 1 << 30;
const MAX_IMAGE_SIDE: u32 = 16_384;

/// Checks everything the evaluator and the renderers take for granted.
pub fn validate(document: &Document<'_>) -> Result<(), LoadError> {
    let check = || -> Result<(), String> {
        finite_numbers(document)?;
        bones(document)?;
        constraints(document)?;
        groups(document)?;
        images(document)?;
        fonts(document)
    };
    check().map_err(LoadError::Invalid)
}

fn finite_numbers(document: &Document<'_>) -> Result<(), String> {
    let mut problem = None;
    walk_document(*document, &mut |field, value| {
        let ok = value.is_finite() && value.abs() <= MAX_MAGNITUDE;
        if !ok {
            problem = Some(format!("{field} is {value}"));
        }
        ok
    });
    problem.map_or(Ok(()), Err)
}

fn bones(document: &Document<'_>) -> Result<(), String> {
    let bones = document.bones().unwrap_or_default();
    for bone in bones {
        if bone.min_rotation() > bone.max_rotation() {
            return Err(format!(
                "bone \"{}\" has a minimum rotation above its maximum",
                bone.id()
            ));
        }
    }
    let parents: HashMap<&str, &str> = bones
        .iter()
        .filter_map(|bone| Some((bone.id(), bone.parent_id()?)))
        .collect();
    match cycle(&parents) {
        Some(id) => Err(format!("bone \"{id}\" is its own ancestor")),
        None => Ok(()),
    }
}

/// A key of `parents` that leads back to itself, if there is one.
fn cycle<'a>(parents: &HashMap<&'a str, &'a str>) -> Option<&'a str> {
    let mut settled: HashSet<&str> = HashSet::new();
    for &start in parents.keys() {
        let mut path: HashSet<&str> = HashSet::new();
        let mut current = Some(start);
        while let Some(id) = current {
            if settled.contains(id) {
                break;
            }
            if !path.insert(id) {
                return Some(id);
            }
            current = parents.get(id).copied();
        }
        settled.extend(path);
    }
    None
}

fn constraints(document: &Document<'_>) -> Result<(), String> {
    for constraint in document.constraints().unwrap_or_default() {
        if constraint.kind() == k::ConstraintKind::Distance
            && !constraint.has_distance()
            && constraint.min_distance() > constraint.max_distance()
        {
            return Err(format!(
                "constraint \"{}\" has a minimum distance above its maximum",
                constraint.id()
            ));
        }
    }
    Ok(())
}

fn groups(document: &Document<'_>) -> Result<(), String> {
    let nodes = document.nodes().unwrap_or_default();
    let limit = nodes.len().saturating_mul(MAX_CHILD_ENTRIES_PER_NODE) + 64;
    let mut entries = 0usize;
    let mut groups: HashMap<&str, Contents<'_>> = HashMap::new();
    for node in nodes {
        let Some(group) = node.component_as_group() else {
            continue;
        };
        let children = group.child_ids().unwrap_or_default();
        entries = entries.saturating_add(children.len());
        if entries > limit {
            return Err("its groups list far more children than it has nodes".to_owned());
        }
        groups.insert(
            node.id(),
            Contents {
                children: children.iter().collect(),
                mask: group.mask_child_id(),
            },
        );
    }

    // A z-order across groups can split a masked group into pieces, and every
    // piece draws the mask again.
    let split = nodes.iter().any(|node| node.draw_order() != 0);
    let mut costs: HashMap<&str, Cost> = HashMap::new();
    let mut total = 0u64;
    for node in nodes {
        let cost = group_cost(node.id(), &groups, &mut costs, split)?;
        total = total.max(cost.draws);
    }
    if total > MAX_DRAWS {
        return Err("its masks are nested too deeply to draw".to_owned());
    }
    Ok(())
}

struct Contents<'a> {
    children: Vec<&'a str>,
    mask: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct Cost {
    /// Group levels from here down.
    depth: usize,
    /// Nodes that draw something.
    leaves: u64,
    /// Draws, masks included.
    draws: u64,
}

const LEAF: Cost = Cost { depth: 0, leaves: 1, draws: 1 };

/// What drawing the node `root` costs, worked out children first without
/// recursion: the depth is what is being checked.
fn group_cost<'a>(
    root: &'a str,
    groups: &HashMap<&'a str, Contents<'a>>,
    costs: &mut HashMap<&'a str, Cost>,
    split: bool,
) -> Result<Cost, String> {
    let mut stack = vec![(root, false)];
    let mut open: HashSet<&str> = HashSet::new();
    while let Some((id, children_done)) = stack.pop() {
        if costs.contains_key(id) {
            continue;
        }
        let Some(group) = groups.get(id) else {
            costs.insert(id, LEAF);
            continue;
        };
        if !children_done {
            if !open.insert(id) {
                return Err(format!("group \"{id}\" contains itself"));
            }
            if open.len() > MAX_GROUP_DEPTH {
                return Err(format!("its groups are nested more than {MAX_GROUP_DEPTH} deep"));
            }
            stack.push((id, true));
            for child in &group.children {
                if open.contains(child) {
                    return Err(format!("group \"{child}\" contains itself"));
                }
                stack.push((child, false));
            }
            continue;
        }
        open.remove(id);
        let mut cost = Cost { depth: 0, leaves: 0, draws: 0 };
        for child in &group.children {
            let child = costs.get(child).copied().unwrap_or(LEAF);
            cost.depth = cost.depth.max(child.depth);
            cost.leaves = cost.leaves.saturating_add(child.leaves);
            cost.draws = cost.draws.saturating_add(child.draws);
        }
        cost.depth += 1;
        if let Some(mask) = group.mask.and_then(|mask| costs.get(mask)) {
            let times = if split { cost.leaves } else { 1 };
            cost.draws = cost.draws.saturating_add(mask.draws.saturating_mul(times));
        }
        if cost.depth > MAX_GROUP_DEPTH {
            return Err(format!("its groups are nested more than {MAX_GROUP_DEPTH} deep"));
        }
        costs.insert(id, cost);
    }
    Ok(costs.get(root).copied().unwrap_or(LEAF))
}

fn images(document: &Document<'_>) -> Result<(), String> {
    let mut total = 0u64;
    // An image several nodes show is decoded once.
    let mut seen: HashSet<&[u8]> = HashSet::new();
    for node in document.nodes().unwrap_or_default() {
        let Some(image) = node.component_as_image() else {
            continue;
        };
        // An image that is no PNG at all draws nothing, as before.
        let Some((width, height)) = image.png_data().and_then(|png| png_size(png.bytes())) else {
            continue;
        };
        let bytes = u64::from(width) * u64::from(height) * 4;
        if width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE || bytes > MAX_IMAGE_BYTES {
            return Err(format!(
                "image \"{}\" is {width} by {height} pixels, which is too large",
                node.id()
            ));
        }
        if image.png_data().is_some_and(|png| seen.insert(png.bytes())) {
            total += bytes;
        }
        if total > MAX_IMAGES_BYTES {
            return Err("its images are too large together".to_owned());
        }
    }
    Ok(())
}

/// The size a PNG's header claims, read without decoding anything.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

/// Refuses a font whose layout tables describe more than the font can hold.
///
/// The shaper reads through every lookup it uses before it shapes anything, and
/// offsets that overlap make a few damaged bytes stand for billions of entries.
/// A font that does not parse at all draws no text, as before.
fn fonts(document: &Document<'_>) -> Result<(), String> {
    let mut seen: HashSet<*const u8> = HashSet::new();
    for face in document.fonts().unwrap_or_default() {
        let Some(data) = face.data() else {
            continue;
        };
        let bytes = data.bytes();
        if seen.insert(bytes.as_ptr()) && !layout_fits(bytes) {
            return Err(format!("font \"{}\" is damaged", face.family()));
        }
    }
    Ok(())
}

/// Entries the layout tables may hold, per byte of the font. A real font shares
/// some tables between lookups; it never reads everything this often.
const LAYOUT_ENTRIES_PER_BYTE: usize = 16;

fn layout_fits(bytes: &[u8]) -> bool {
    let Ok(font) = skrifa::FontRef::new(bytes) else {
        return true;
    };
    let mut budget = bytes.len().saturating_mul(LAYOUT_ENTRIES_PER_BYTE) + (64 << 10);
    [(b"GSUB", true), (b"GPOS", false)].iter().all(|(tag, substitutes)| {
        font.table_data(skrifa::Tag::new(tag)).is_none_or(|table| {
            spend_lookups(table.as_bytes(), *substitutes, &mut budget).is_some()
        })
    })
}

/// Counts what the shaper reads of one layout table: per subtable its coverage,
/// and for ligatures every ligature. `None` once the budget is gone.
///
/// The offsets are followed by hand because the shaper takes each subtable on its
/// own terms, where the typed reader assumes they are all of the first one's kind.
fn spend_lookups(table: &[u8], substitutes: bool, budget: &mut usize) -> Option<()> {
    // An offset out of bounds reads as an empty table, as it does for the shaper.
    let number = |at: usize| match table.get(at..at + 2) {
        Some(bytes) => usize::from(u16::from_be_bytes([bytes[0], bytes[1]])),
        None => 0,
    };
    let mut spend = |entries: usize| {
        *budget = budget.checked_sub(entries + 1)?;
        Some(())
    };
    let extension = if substitutes { 7 } else { 9 };
    let context = if substitutes { 5 } else { 7 };

    let lookups = number(8);
    if lookups == 0 {
        return Some(());
    }
    for lookup in 0..number(lookups) {
        let lookup = lookups + number(lookups + 2 + 2 * lookup);
        for subtable in 0..number(lookup + 4) {
            let mut kind = number(lookup);
            let mut subtable = lookup + number(lookup + 6 + 2 * subtable);
            if kind == extension {
                kind = number(subtable + 2);
                subtable += (number(subtable + 4) << 16) + number(subtable + 6);
            }
            let format = number(subtable);
            let coverage = match (kind, format) {
                (kind, 3) if kind == context => number(subtable + 6),
                (kind, 3) if kind == context + 1 => {
                    number(subtable + 6 + 2 * number(subtable + 2))
                }
                _ => number(subtable + 2),
            };
            spend(number(subtable + coverage + 2))?;
            if substitutes && kind == 4 {
                for set in 0..number(subtable + 4) {
                    let set = subtable + number(subtable + 6 + 2 * set);
                    spend(number(set))?;
                }
            }
        }
    }
    Some(())
}
