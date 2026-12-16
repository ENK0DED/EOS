import { shallowRef } from "vue";
import type { Point } from "./parts";
import { point } from "./projection";

const initial = {
  bearing: Math.atan2(40, 36),
  elevation: Math.atan2(30, Math.hypot(40, 36)),
  zoom: 1,
  x: 0,
  y: 0,
};
export type Orbit = typeof initial;
export type Inspector = {
  still: boolean;
  pose: () => Orbit;
  project: (projection: (xyz: Point) => number[]) => void;
};
const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, v));

export function drawingPosition(pose: Orbit, xyz: Point) {
  const [x, y] = point(...xyz);
  return [0.5 + (x / 400 - 0.5) * pose.zoom + pose.x, 0.5 + (y / 320 - 0.5) * pose.zoom + pose.y];
}

export function useOrbit(rotate: () => boolean) {
  const pose = shallowRef(initial);
  const pointers = new Map<number, [number, number]>();
  function reset() {
    pose.value = initial;
    pointers.clear();
  }
  function change(dx: number, dy: number, pan = false, factor = 1) {
    const { zoom, bearing, elevation, x, y } = pose.value;
    const scale = clamp(zoom * factor, 1, 4);
    const edge = (scale - 1) / 2;
    pose.value = {
      zoom: scale,
      bearing: bearing - (pan ? 0 : dx * 4.8),
      elevation: clamp(elevation + (pan ? 0 : dy * 2.7), 0.14, 1.33),
      x: clamp((x * scale) / zoom + (pan ? dx : 0), -edge, edge),
      y: clamp((y * scale) / zoom + (pan ? dy : 0), -edge, edge),
    };
  }
  function zoom(factor: number) {
    change(0, 0, false, factor);
  }
  function key(e: KeyboardEvent) {
    const pan = e.shiftKey || !rotate();
    switch (e.key) {
      case "Home":
        reset();
        break;
      case "+":
      case "=":
        zoom(1.25);
        break;
      case "-":
        zoom(0.8);
        break;
      case "ArrowLeft":
        change(-0.06, 0, pan);
        break;
      case "ArrowRight":
        change(0.06, 0, pan);
        break;
      case "ArrowDown":
        change(0, 0.06, pan);
        break;
      case "ArrowUp":
        change(0, -0.06, pan);
        break;
      default:
        return;
    }
    e.preventDefault();
  }
  function down(e: PointerEvent) {
    if (e.button !== 0) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, [e.clientX, e.clientY]);
  }
  function move(e: PointerEvent) {
    const prev = pointers.get(e.pointerId);
    if (!prev) return;
    const target = e.currentTarget as HTMLElement;
    const dx = (e.clientX - prev[0]) / target.clientWidth;
    const dy = (e.clientY - prev[1]) / target.clientHeight;
    pointers.set(e.pointerId, [e.clientX, e.clientY]);
    const other = [...pointers].find(([id]) => id !== e.pointerId)?.[1];
    if (!other) return change(dx, dy, e.shiftKey || !rotate());
    const before = Math.hypot(other[0] - prev[0], other[1] - prev[1]);
    const next = Math.hypot(other[0] - e.clientX, other[1] - e.clientY);
    change(dx / 2, dy / 2, true, before > 4 ? next / before : 1);
  }
  function up(e: PointerEvent) {
    pointers.delete(e.pointerId);
  }
  function wheel(e: WheelEvent) {
    e.preventDefault();
    zoom(Math.exp(-clamp(e.deltaY * (e.deltaMode === 0 ? 1 : 16), -180, 180) * 0.002));
  }
  return {
    pose,
    reset,
    change,
    zoom,
    events: {
      pointerdown: down,
      pointermove: move,
      pointerup: up,
      pointercancel: up,
      lostpointercapture: up,
      keydown: key,
      wheel,
    },
  };
}
