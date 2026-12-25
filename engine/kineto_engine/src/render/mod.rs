#[cfg(all(feature = "android-render", target_os = "android"))]
pub mod android_surface;
#[cfg(feature = "metal-render")]
pub mod metal_surface;
pub mod assets;
pub mod hit_test;
pub mod text_layout;
#[cfg(feature = "vello-render")]
mod vello_layers;
pub mod vello_scene;
#[cfg(any(feature = "metal-render", feature = "android-render"))]
pub mod wgpu_surface;

#[cfg(all(feature = "android-render", target_os = "android"))]
pub use android_surface::{AndroidRenderSurface, AndroidSurfaceError};
#[cfg(feature = "metal-render")]
pub use metal_surface::{MetalRenderSurface, MetalSurfaceError};
pub use vello_scene::{
    blur_kernel, build_hit_scene, build_render_scene, build_render_scene_with, camera_affine, component_support,
    document_point, fit_transform, layer_ops, paint_order, path_segments, skew_affine, solo_child,
    sorted_siblings,
    ComponentSupport, LayerOp, RenderBlendMode, RenderLayer, RenderLayerKind, RenderMask,
    RenderShadow,
    ContourSegments,
    CubicSegment, RenderCap, RenderColor, RenderCommand, RenderGradientStop,
    RenderJoin, RenderPaint, RenderPathContour,
    RenderPathPoint, RenderScene, RenderShape, RenderSpread, RenderStroke, RenderStrokeAlign,
    RenderTransform, trim_windows, TrimWindow,
};

#[cfg(feature = "vello-render")]
pub use vello_scene::{build_vello_scene, build_vello_scene_fitted};
#[cfg(any(feature = "vello-render", feature = "web-runtime"))]
pub use vello_scene::trim_outline;
#[cfg(any(feature = "metal-render", feature = "android-render"))]
pub use wgpu_surface::{prepare_gpu, SurfaceSize, WgpuRenderSurface, WgpuSurfaceError};
