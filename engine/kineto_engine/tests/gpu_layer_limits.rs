//! vello 0.9 allocates its GPU buffers at fixed sizes and, when a frame needs
//! more, writes no pixels at all while still returning `Ok`. A test of the
//! encoded scene cannot see that, so these render on the host's own GPU at
//! real device sizes and read the pixels back.
//!
//! Run with `--features metal-render` on a Mac. Without a usable adapter the
//! tests report that they were skipped.
#![cfg(all(feature = "metal-render", target_os = "macos"))]

use kineto_engine::hierarchy::IDENTITY;
use kineto_engine::render::{
    build_vello_scene_fitted, RenderBlendMode, RenderColor, RenderCommand, RenderLayer,
    RenderLayerKind, RenderMask, RenderPaint, RenderScene, RenderShape, RenderTransform,
};
use vello::util::RenderContext;
use vello::wgpu;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions};

/// The largest iPad the runtime targets (13-inch, landscape).
const IPAD: (u32, u32) = (2752, 2064);
const CANVAS: (f64, f64) = (800.0, 600.0);
const PAGE: RenderColor = RenderColor { r: 0, g: 128, b: 0, a: 255 };
const INK: RenderColor = RenderColor { r: 255, g: 0, b: 0, a: 255 };

struct Image {
    width: u32,
    rgba: Vec<u8>,
}

impl Image {
    /// The pixel at a point of the 800x600 canvas, which fills the surface.
    fn at(&self, x: f64, y: f64) -> [u8; 4] {
        let scale = self.width as f64 / CANVAS.0;
        let i = ((y * scale) as usize * self.width as usize + (x * scale) as usize) * 4;
        self.rgba[i..i + 4].try_into().expect("four channels")
    }
}

fn render(scene: &RenderScene, (width, height): (u32, u32)) -> Option<Image> {
    let mut context = RenderContext::new();
    let Some(id) = pollster::block_on(context.device(None)) else {
        eprintln!("skipped: no GPU adapter");
        return None;
    };
    let handle = &context.devices[id];
    let (device, queue) = (&handle.device, &handle.queue);
    let mut renderer = Renderer::new(
        device,
        RendererOptions {
            use_cpu: false,
            antialiasing_support: AaSupport::area_only(),
            num_init_threads: std::num::NonZeroUsize::new(1),
            pipeline_cache: None,
        },
    )
    .expect("renderer");
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let encoded = build_vello_scene_fitted(scene, Some((width as f64, height as f64)));
    renderer
        .render_to_texture(
            device,
            queue,
            &encoded,
            &texture.create_view(&Default::default()),
            &RenderParams {
                base_color: vello::peniko::Color::TRANSPARENT,
                width,
                height,
                antialiasing_method: AaConfig::Area,
            },
        )
        .expect("render");

    let stride = (width * 4).next_multiple_of(256);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: stride as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.expect("map"));
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    let mapped = buffer.slice(..).get_mapped_range();
    let rgba = mapped
        .chunks(stride as usize)
        .flat_map(|row| row[..width as usize * 4].iter().copied())
        .collect();
    Some(Image { width, rgba })
}

fn command(id: &str, shape: RenderShape, color: RenderColor, at: (f64, f64)) -> RenderCommand {
    RenderCommand {
        node_id: id.to_owned(),
        node_name: id.to_owned(),
        opacity: 1.0,
        parent: IDENTITY,
        transform: RenderTransform { x: at.0, y: at.1, ..Default::default() },
        shape,
        fills: vec![RenderPaint::Solid(color)],
        stroke: None,
        shadows: vec![],
        inner_shadows: vec![],
        blur: None,
        clip: None,
        layers: vec![],
        blend_mode: RenderBlendMode::Normal,
    }
}

fn rect(width: f64, height: f64) -> RenderShape {
    RenderShape::Rectangle { width, height, corner_radius: 0.0 }
}

fn scene(commands: Vec<RenderCommand>, masks: Vec<RenderMask>) -> RenderScene {
    let mut all = vec![command("page", rect(CANVAS.0, CANVAS.1), PAGE, (0.0, 0.0))];
    all.extend(commands);
    RenderScene {
        commands: all,
        canvas: CANVAS,
        camera: IDENTITY,
        background: None,
        masks,
    }
}

fn blurred(id: &str, width: f64, height: f64, at: (f64, f64), blur: f64) -> RenderCommand {
    let mut node = command(id, RenderShape::Ellipse { width, height }, INK, at);
    node.blur = Some(blur);
    node
}

fn page_color() -> [u8; 4] {
    [PAGE.r, PAGE.g, PAGE.b, PAGE.a]
}

#[test]
fn a_blurred_shape_never_costs_the_frame() {
    let wide = scene(vec![blurred("glow", 700.0, 500.0, (50.0, 50.0), 20.0)], vec![]);
    let Some(image) = render(&wide, IPAD) else { return };
    assert_eq!(image.at(2.0, 2.0), page_color(), "the page itself must draw");
    let centre = image.at(400.0, 300.0);
    assert!(centre[0] >= 250 && centre[1] <= 5, "solid middle, got {centre:?}");
    // The edge of the ellipse is halfway down the gaussian.
    let edge = image.at(50.0, 300.0);
    assert!((90..=165).contains(&edge[0]), "soft edge, got {edge:?}");
}

#[test]
fn many_blurred_shapes_share_the_budget() {
    let nodes = (0..12)
        .map(|i| {
            let at = (20.0 + (i % 4) as f64 * 190.0, 20.0 + (i / 4) as f64 * 190.0);
            blurred(&format!("glow-{i}"), 180.0, 170.0, at, 24.0)
        })
        .collect();
    let Some(image) = render(&scene(nodes, vec![]), IPAD) else { return };
    assert_eq!(image.at(1.0, 598.0), page_color());
    for i in 0..12 {
        let at = (110.0 + (i % 4) as f64 * 190.0, 105.0 + (i / 4) as f64 * 190.0);
        let centre = image.at(at.0, at.1);
        assert!(centre[0] >= 245, "glow {i}, got {centre:?}");
    }
}

/// Fading character > masked group > fading group > masked group.
#[test]
fn deeply_nested_groups_never_cost_the_frame() {
    let composite = |id: &str| RenderLayer {
        group_id: id.to_owned(),
        kind: RenderLayerKind::Composite { opacity: 0.5, blend_mode: RenderBlendMode::Normal },
    };
    let mask = |id: &str, mask: usize| RenderLayer {
        group_id: id.to_owned(),
        kind: RenderLayerKind::Mask { mask },
    };
    let artwork = |group: &str, w: f64| RenderMask {
        group_id: group.to_owned(),
        mask_node_id: format!("{group}-mask"),
        commands: vec![command(&format!("{group}-mask"), rect(w, 600.0), INK, (0.0, 0.0))],
    };
    let mut art = command("art", rect(800.0, 600.0), INK, (0.0, 0.0));
    art.layers = vec![composite("a"), mask("b", 0), composite("c"), mask("d", 1)];
    let nested = scene(vec![art], vec![artwork("b", 600.0), artwork("d", 400.0)]);
    let Some(image) = render(&nested, IPAD) else { return };
    assert_eq!(image.at(700.0, 300.0), page_color(), "outside both masks");
    assert_eq!(image.at(500.0, 300.0), page_color(), "outside the inner mask");
    let inside = image.at(200.0, 300.0);
    assert!((60..=68).contains(&inside[0]), "a quarter of the ink, got {inside:?}");
}
