/** Shared axonometric view. The entrance faces +Z, heights and ground distances are in metres. */
export function point(x: number, y: number, z: number) {
  return [200 + 9.36 * (x - z), 199 + 4.42 * (x + z) - 11.8 * y];
}
export const pos = (x: number, y: number, z: number) =>
  "translate(" + point(x, y, z).join(" ") + ")";
export const front = (x: number, y: number, z: number) =>
  pos(x, y, z) + " matrix(9.36 4.42 0 11.8 0 0)";
export const side = (x: number, y: number, z: number) =>
  pos(x, y, z) + " matrix(9.36 -4.42 0 11.8 0 0)";
export const top = (x: number, y: number, z: number) =>
  pos(x, y, z) + " matrix(9.36 4.42 -9.36 4.42 0 0)";
export const polygon = (...points: number[][]) =>
  points.map(([x, y, z]) => point(x, y, z).join(",")).join(" ");
