// The screen overlay: see `grid.wgsl`.
#import citronad::grid::pixel_color

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return pixel_color(position.xy);
}
