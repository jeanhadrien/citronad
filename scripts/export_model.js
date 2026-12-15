// Bake the lightcycle model into the client's glTF: `just export-model`.
//
// A Baku (`ba`) program, run with `--root` at the repo root. It opens the
// source .blend, evaluates the object's Geometry Nodes into a plain mesh and
// puts it in the rider frame the client draws in (`client-render/src/rider.rs`):
// unit length, nose tip on x = 0, body along -X, tyres on z = 0, centred on
// y = 0, Z up. The axes are kept as they are (no glTF Y-up swap), so Bevy's
// Z-up world reads the file as it is. The .blend itself is never saved.

import { Matrix, Vector } from 'mathutils';

const SOURCE = 'assets/lightcycle_volume.blend';
const OBJECT = 'Tron_Lightcycle_Monocoque';
const OUT = 'crates/client/assets/models/lightcycle.glb';

// `fs.stat` gives the absolute path, which Blender's operators need.
const root = fs.stat('justfile').path.replace(/^\\\\\?\\/, '').replace(/[\\/]justfile$/, '');
const abs = (p) => `${root}/${p}`.replaceAll('\\', '/');

function bounds(mesh) {
  const lo = [Infinity, Infinity, Infinity];
  const hi = [-Infinity, -Infinity, -Infinity];
  for (const v of mesh.vertices) {
    for (let i = 0; i < 3; i++) {
      lo[i] = Math.min(lo[i], v.co[i]);
      hi[i] = Math.max(hi[i], v.co[i]);
    }
  }
  return { lo, hi };
}

await ba.session.open({ path: abs(SOURCE) });
const source = D.objects.get(OBJECT);
if (!source) throw new Error(`${SOURCE} has no object '${OBJECT}'`);

// Geometry Nodes evaluated into a standalone mesh, in world space.
const depsgraph = C.evaluated_depsgraph_get();
const mesh = D.meshes.new_from_object(source.evaluated_get(depsgraph));
mesh.transform(source.matrix_world);

const { lo, hi } = bounds(mesh);
const length = hi[0] - lo[0];
if (!(length > 0)) throw new Error(`'${OBJECT}' has no length along X`);
const toOrigin = Matrix.Translation(Vector([-hi[0], -(lo[1] + hi[1]) / 2, -lo[2]]));
mesh.transform(Matrix.Scale(1 / length, 4).matmul(toOrigin));

const baked = D.objects.new('lightcycle', mesh);
C.scene.collection.objects.link(baked);
for (const o of C.view_layer.objects) o.select_set(false);
baked.select_set(true);
C.view_layer.objects.active = baked;

bpy.ops.export_scene.gltf({
  filepath: abs(OUT),
  export_format: 'GLB',
  use_selection: true,
  export_yup: false,
  export_apply: false,
  export_materials: 'NONE',
  export_texcoords: false,
  export_normals: true,
  export_tangents: false,
  export_attributes: false,
  export_extras: false,
  export_cameras: false,
  export_lights: false,
  export_animations: false,
  export_skins: false,
  export_morph: false,
});

const out = bounds(mesh);
return {
  file: OUT,
  source_length: length,
  vertices: mesh.vertices.length,
  faces: mesh.polygons.length,
  min: out.lo,
  max: out.hi,
};
