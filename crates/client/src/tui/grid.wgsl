// The grid: one texel of `cells` per character cell, its glyph's coverage read
// from the atlas, and the alpha rule (`raster.rs` header) applied here.
// Colours are sRGB-encoded bytes: the maths runs on them as the CPU did, then
// the result is made linear, as every Bevy material outputs.
#define_import_path tron_zero::grid

struct Grid {
    // Columns, rows, cell width and height in pixels.
    grid: vec4<u32>,
    // Atlas slots per row, gutter, then the grid's top-left in window pixels.
    atlas: vec4<u32>,
    // Backing opacity.
    look: vec4<f32>,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(0) var<uniform> g: Grid;
@group(#{MATERIAL_BIND_GROUP}) @binding(1) var cells: texture_2d<u32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(2) var atlas: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(3) var atlas_sampler: sampler;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn unpack(rgb: u32) -> vec3<f32> {
    return vec3<f32>(vec3<u32>((rgb >> 16u) & 255u, (rgb >> 8u) & 255u, rgb & 255u)) / 255.0;
}

// Top-left texel of the cell's glyph in the atlas.
fn glyph_origin(cell: vec4<u32>) -> vec2<u32> {
    let slot = cell.x & 0xffffu;
    let stride = g.grid.zw + vec2<u32>(g.atlas.y);
    return vec2<u32>(slot % g.atlas.x, slot / g.atlas.x) * stride;
}

// The cell's pixel, given the glyph coverage there. Fill (cell.x >> 16): 0
// clear, 1 backing, 2 solid.
fn cell_color(cell: vec4<u32>, cov: f32) -> vec4<f32> {
    let fill = (cell.x >> 16u) & 3u;
    let fg = unpack(cell.y);
    if fill == 2u {
        return vec4<f32>(srgb_to_linear(mix(unpack(cell.z), fg, cov)), 1.0);
    }
    let backing = select(0.0, g.look.x, fill == 1u);
    let alpha = cov + (1.0 - cov) * backing;
    // Straight alpha: the colour is the glyph's where the box is thin.
    let rgb = cov * fg / max(alpha, 1e-6);
    return vec4<f32>(srgb_to_linear(rgb), alpha);
}

// Overlay: the pixel at framebuffer position `frag`, one texel per pixel.
fn pixel_color(frag: vec2<f32>) -> vec4<f32> {
    let size = g.grid.xy * g.grid.zw;
    let p = min(vec2<u32>(max(floor(frag) - vec2<f32>(g.atlas.zw), vec2<f32>(0.0))), size - vec2<u32>(1u));
    let cell = textureLoad(cells, vec2<i32>(p / g.grid.zw), 0);
    let at = glyph_origin(cell) + p % g.grid.zw;
    return cell_color(cell, textureLoad(atlas, vec2<i32>(at), 0).r);
}

// Name tag: `uv` runs over the whole grid; the atlas is sampled filtered.
fn uv_color(uv: vec2<f32>) -> vec4<f32> {
    let cell_px = vec2<f32>(g.grid.zw);
    let px = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * vec2<f32>(g.grid.xy) * cell_px;
    let at_cell = min(vec2<u32>(px / cell_px), g.grid.xy - vec2<u32>(1u));
    let cell = textureLoad(cells, vec2<i32>(at_cell), 0);
    let local = px - vec2<f32>(at_cell) * cell_px;
    let texel = vec2<f32>(glyph_origin(cell)) + local;
    let cov = textureSample(atlas, atlas_sampler, texel / vec2<f32>(textureDimensions(atlas))).r;
    return cell_color(cell, cov);
}
