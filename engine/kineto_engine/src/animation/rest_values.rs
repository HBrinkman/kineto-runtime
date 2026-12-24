//! The document's own value for an animated property: the floor a partially
//! weighted sample fades up from.
//!
//! Mirrors `nodeBaseValueResolver` / `baseValueFor` on the editor side. Only
//! node-backed properties resolve. Bones, IK targets, the camera and
//! constraints are not nodes, and gradient stops are keyed per node rather
//! than per stop here, so those seed from their first sample instead.

use std::collections::HashMap;

use super::blend::{BaseValues, LayerSample};
use super::timeline_eval::{MorphVertex, PropertyValue};
use crate::format;
use crate::format::generated::kineto as fb;

/// Rest values for every property a partially weighted sample touches. Empty,
/// at no cost, when every sample lands whole: that is ordinary playback.
pub fn rest_values_for(document: &format::Document<'_>, samples: &[LayerSample]) -> BaseValues {
    let partial: Vec<&LayerSample> = samples
        .iter()
        .filter(|sample| sample.enabled && sample.weight > 0.0 && sample.weight < 1.0)
        .collect();
    let mut rest: BaseValues = HashMap::new();
    if partial.is_empty() {
        return rest;
    }
    for node in document.nodes().unwrap_or_default() {
        for sample in &partial {
            let Some(values) = sample.overrides.get(node.id()) else {
                continue;
            };
            for key in values.keys() {
                if let Some(value) = rest_value(node, key) {
                    rest.entry(node.id().to_owned())
                        .or_default()
                        .insert(key.clone(), value);
                }
            }
        }
    }
    rest
}

fn rest_value(node: format::Node<'_>, key: &str) -> Option<PropertyValue> {
    let transform = node.transform();
    let of = |read: fn(&fb::Transform<'_>) -> f32, neutral: f64| {
        transform.as_ref().map_or(neutral, |t| f64::from(read(t)))
    };
    let stroke = stroke_of(node);
    let of_stroke = |read: fn(&fb::Stroke<'_>) -> f32, neutral: f64| {
        stroke.as_ref().map_or(neutral, |s| f64::from(read(s)))
    };
    let scalar = match key {
        "positionX" => of(|t| t.x(), 0.0),
        "positionY" => of(|t| t.y(), 0.0),
        "rotation" => of(|t| t.rotation(), 0.0),
        "scaleX" => of(|t| t.scale_x(), 1.0),
        "scaleY" => of(|t| t.scale_y(), 1.0),
        "anchorX" => of(|t| t.anchor_x(), 0.0),
        "anchorY" => of(|t| t.anchor_y(), 0.0),
        "skewX" | "skewY" | "letterSpacing" => 0.0,
        "lineHeight" => 1.0,
        "opacity" => f64::from(node.opacity()),
        "width" => size_of(node).0,
        "height" => size_of(node).1,
        "cornerRadius" => node
            .component_as_shape()
            .and_then(|shape| shape.geometry_as_rectangle())
            .map_or(0.0, |rect| f64::from(rect.corner_radius())),
        "fontSize" => node
            .component_as_text()
            .map_or(16.0, |text| f64::from(text.font_size())),
        "strokeWidth" => of_stroke(|s| s.width(), 0.0),
        "strokeTrimStart" => of_stroke(|s| s.trim_start(), 0.0),
        "strokeTrimEnd" => of_stroke(|s| s.trim_end(), 1.0),
        "strokeTrimOffset" => of_stroke(|s| s.trim_offset(), 0.0),
        "drawOrder" => f64::from(node.draw_order()),
        "soloIndex" => solo_index(node),
        "fillColor" => return Some(PropertyValue::Color(fill_color(node).unwrap_or(BLACK))),
        "strokeColor" => {
            let color = stroke.and_then(|s| s.color().map(argb));
            return Some(PropertyValue::Color(color.unwrap_or(BLACK)));
        }
        "pathData" => return path_of(node).map(PropertyValue::Path),
        _ => return None,
    };
    Some(PropertyValue::Scalar(scalar))
}

const BLACK: u32 = 0xFF00_0000;

fn argb(color: &format::Color) -> u32 {
    u32::from_be_bytes([color.a(), color.r(), color.g(), color.b()])
}

fn stroke_of(node: format::Node<'_>) -> Option<fb::Stroke<'_>> {
    node.component_as_shape()
        .and_then(|shape| shape.stroke())
        .or_else(|| node.component_as_path().and_then(|path| path.stroke()))
        .or_else(|| {
            node.component_as_compound_path()
                .and_then(|path| path.stroke())
        })
}

fn size_of(node: format::Node<'_>) -> (f64, f64) {
    let size = |w: f32, h: f32| (f64::from(w), f64::from(h));
    if let Some(shape) = node.component_as_shape() {
        if let Some(rect) = shape.geometry_as_rectangle() {
            return size(rect.width(), rect.height());
        }
        if let Some(ellipse) = shape.geometry_as_ellipse() {
            return size(ellipse.width(), ellipse.height());
        }
    }
    if let Some(text) = node.component_as_text() {
        return size(text.width(), text.height());
    }
    if let Some(image) = node.component_as_image() {
        return size(image.width(), image.height());
    }
    (0.0, 0.0)
}

/// The first fill's colour, newest encoding first, as the renderer reads it.
fn fill_color(node: format::Node<'_>) -> Option<u32> {
    let (list, single, legacy) = if let Some(shape) = node.component_as_shape() {
        (shape.fills_v2(), shape.fill_v2(), shape.fill())
    } else if let Some(path) = node.component_as_path() {
        (path.fills_v2(), path.fill_v2(), path.fill())
    } else if let Some(path) = node.component_as_compound_path() {
        (path.fills_v2(), path.fill_v2(), path.fill())
    } else {
        return node.component_as_text()?.color().map(argb);
    };
    let first = list.filter(|fills| !fills.is_empty()).map(|fills| fills.get(0));
    first
        .or(single)
        .and_then(|fill| fill.kind_as_solid_fill())
        .and_then(|fill| fill.color().map(argb))
        .or_else(|| legacy.and_then(|fill| fill.color().map(argb)))
}

/// The solo child's position in the group's children; -1 for none.
fn solo_index(node: format::Node<'_>) -> f64 {
    node.component_as_group()
        .and_then(|group| {
            let solo = group.solo_child_id()?;
            group.child_ids()?.iter().position(|id| id == solo)
        })
        .map_or(-1.0, |index| index as f64)
}

fn path_of(node: format::Node<'_>) -> Option<Vec<MorphVertex>> {
    let path = node.component_as_path()?;
    let pair = |x: f32, y: f32| (f64::from(x), f64::from(y));
    if let Some(nodes) = path.nodes_v2().filter(|nodes| !nodes.is_empty()) {
        return Some(
            nodes
                .iter()
                .map(|n| MorphVertex {
                    anchor: pair(n.anchor_x(), n.anchor_y()),
                    in_handle: pair(n.in_handle_x(), n.in_handle_y()),
                    out_handle: pair(n.out_handle_x(), n.out_handle_y()),
                })
                .collect(),
        );
    }
    Some(
        path.nodes()?
            .iter()
            .map(|n| MorphVertex {
                anchor: pair(n.anchor_x(), n.anchor_y()),
                in_handle: pair(n.in_handle_x(), n.in_handle_y()),
                out_handle: pair(n.out_handle_x(), n.out_handle_y()),
            })
            .collect(),
    )
}
