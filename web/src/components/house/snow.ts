import { PlaneGeometry, type Group } from "three/webgpu";
import { surface } from "./materials";
import { mesh } from "./parts";

const drift = surface(0xedf6fc);

/** Snow collects along the lower lip of each panel, with uneven melt at its upper edge. */
export function panelSnow(
  module: Group,
  snow: number,
  offset: number,
  width: number,
  length: number,
  top: number,
) {
  if (snow <= 0) return;
  const patch = new PlaneGeometry(width, 1, 24, 6);
  const vertices = patch.attributes.position;
  for (let i = 0; i < vertices.count; i++) {
    const across = vertices.getX(i) + offset;
    const uphill = vertices.getY(i) + 0.5;
    const depth =
      Math.min(length / 2, 1) *
      snow *
      (0.6 +
        0.22 * Math.sin(across * 2) +
        0.1 * Math.cos(across * 9) +
        0.04 * Math.sin(across * 25));
    const height = 0.012 + snow * 0.066 * Math.sin(Math.PI * uphill);
    vertices.setY(i, uphill * depth);
    vertices.setZ(i, height);
  }
  patch.computeVertexNormals();
  mesh(module, patch, drift, [0, top, length / 2]).rotation.x = -Math.PI / 2;
}
