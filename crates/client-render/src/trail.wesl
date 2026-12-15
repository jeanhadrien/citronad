// A trail: the rider's color lit by the scene, a lighter top, and diagonal
// stripes painted on the sides. `uv` is (distance along the leg, height), see
// `wall.rs`: the stripes belong to the world, not to the camera or the head.
// `uv_b.x` is how close the emitter is (0 to 1, `trail_head.rs`): the trail
// fades out and turns white toward it.
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

struct Trail {
    // Top and stripes toward white, camera distance where stripes are gone,
    // lit fraction of a period.
    look: vec4<f32>,
    // Period along the trail, length shift per unit of height.
    stripe: vec4<f32>,
    // Head fade, head glow.
    head: vec4<f32>,
}
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> trail: Trail;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    let base = pbr_input.material.base_color.rgb;

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);

    let top = step(0.5, in.world_normal.z);
    let side = 1.0 - step(0.5, abs(in.world_normal.z));

    // Stripes: a square wave of the diagonal coordinate, about a pixel of
    // ramp at each edge, averaged out where a period is under a few pixels.
    let t = (in.uv.x + in.uv.y * trail.stripe.y) / trail.stripe.x;
    let w = max(fwidth(t), 1e-4);
    let duty = trail.look.w;
    let c = abs(fract(t - 0.5 * duty + 0.5) - 0.5);
    var cover = clamp((0.5 * duty - c) / w + 0.5, 0.0, 1.0);
    cover = mix(cover, duty, smoothstep(0.25, 0.5, w));
    let far = trail.look.z;
    let near = 1.0 - smoothstep(0.5 * far, far, distance(view.world_position, in.world_position.xyz));
    let stripe = side * cover * near;

    var rgb = out.color.rgb;
    rgb = mix(rgb, mix(base, vec3<f32>(1.0), trail.look.y), stripe);
    rgb = mix(rgb, mix(base, vec3<f32>(1.0), trail.look.x), top);

    // Every `wall` mesh carries `UV_1`; the guard keeps a mesh without it valid.
    var near_head = 0.0;
    @if(VERTEX_UVS_B) {
        near_head = clamp(in.uv_b.x, 0.0, 1.0);
    }
    let h2 = near_head * near_head;
    rgb = mix(rgb, vec3<f32>(1.0), clamp(trail.head.y * h2, 0.0, 1.0));
    let alpha = out.color.a * clamp(1.0 - trail.head.x * h2, 0.0, 1.0);
    // A blended trail writes depth: what is all but gone must not hide others.
    if alpha < 0.004 {
        discard;
    }
    out.color = vec4<f32>(rgb, alpha);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
