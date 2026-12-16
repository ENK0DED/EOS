/** The model uses metres, with Y up, the entry and garage doors facing +Z. */
import {
  BoxGeometry,
  InstancedMesh,
  Group,
  Mesh,
  PointLight,
  type BufferGeometry,
  type Material,
  type Object3D,
} from "three/webgpu";

export type Point = [number, number, number];

export function group(parent: Object3D, at: Point) {
  const part = new Group();
  part.position.set(...at);
  parent.add(part);
  return part;
}

export function mesh(parent: Object3D, shape: BufferGeometry, finish: Material, at: Point) {
  const part = new Mesh(shape, finish);
  part.position.set(...at);
  part.castShadow = part.receiveShadow = true;
  parent.add(part);
  return part;
}

const cube = new BoxGeometry();
export function box(parent: Object3D, finish: Material, size: Point, at: Point) {
  const part = mesh(parent, cube, finish, at);
  part.scale.set(...size);
  return part;
}

export function warmLight(parent: Object3D, at: Point, intensity: number) {
  const light = new PointLight(0xffad56, intensity * 1.65, 3.35);
  light.position.set(...at);
  parent.add(light);
}

// Repeated trim, slats, mullions and furnishings share a draw call per finish.
// Keep moving parts and transmissive panes separate for animation and sorting.
export function batchHouse(root: Group) {
  const groups = new Map<BufferGeometry, Map<Material, Mesh[]>>();
  root.updateMatrixWorld(true);
  root.traverseVisible((part) => {
    if (
      !(part instanceof Mesh) ||
      part instanceof InstancedMesh ||
      Array.isArray(part.material) ||
      part.morphTargetInfluences ||
      part.children.length > 0 ||
      !part.castShadow ||
      part.userData.moving ||
      part.material.transmission ||
      part.material.transparent
    )
      return;
    const finish = part.material;
    const geometry = part.geometry;
    let finishes = groups.get(geometry);
    if (!finishes) {
      finishes = new Map();
      groups.set(geometry, finishes);
    }
    const parts: Mesh[] = finishes.get(finish) ?? [];
    parts.push(part);
    finishes.set(finish, parts);
  });
  for (const [geometry, finishes] of groups)
    for (const [finish, parts] of finishes) {
      if (parts.length < 3) continue;
      const batch = new InstancedMesh(geometry, finish, parts.length);
      batch.castShadow = batch.receiveShadow = true;
      parts.forEach((part, index) => {
        batch.setMatrixAt(index, part.matrixWorld);
        part.removeFromParent();
      });
      root.add(batch);
    }
}
