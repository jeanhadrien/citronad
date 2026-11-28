// A name tag: see `grid.wgsl`.
#import bevy_pbr::forward_io::VertexOutput
#import tron_zero::grid::uv_color

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    return uv_color(in.uv);
}
