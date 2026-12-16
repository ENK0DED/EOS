import { RenderTarget, Vector4, type Node, type Renderer, type Texture } from "three/webgpu";
import { Fn, If, mix, screenUV, texture, uniform, vec4 } from "three/tsl";
import type { Weather } from "@/domain/weather";
import { snowCover } from "./layout";

/** Smooth the start and end of both the surface and atmospheric cross-fades. */
export function fadeWeight(elapsed: number, duration: number) {
  const p = Math.min(1, Math.max(0, elapsed / duration));
  return p * p * (3 - 2 * p);
}

interface Crop {
  width: number;
  extra: number;
  above: number;
}

export function surfaceChange(from: Weather, to: Weather) {
  const damp = (w: Weather) => (w.precipitation === "none" ? (w.wet ?? 0) : 1);
  return snowCover(from) !== snowCover(to) || damp(from) !== damp(to) || from.icy !== to.icy;
}

// The dashboard extends its precipitation canvas above and beside the house.
// Reproject the *same* plot pixels when that padding or the resolution changes.
export function priorUV(before: Crop, after: Crop) {
  const scale = before.width / after.width;
  const w = before.width + 2 * before.extra;
  const h = before.width * 0.8 + before.above;
  return new Vector4(
    ((after.width + 2 * after.extra) * scale) / w,
    ((after.width * 0.8 + after.above) * scale) / h,
    (before.extra - after.extra * scale) / w,
    (before.above - after.above * scale) / h,
  );
}

/** Dissolve accumulated snow and wet finishes without rendering a second garden. */
export function surfaceFade(renderer: Renderer, source: Texture, current: Node<"vec4">) {
  const prior = new RenderTarget(1, 1, { type: source.type, depthBuffer: false });
  const transform = uniform(new Vector4());
  const amount = uniform(0);
  let crop = { width: 900, extra: 0, above: 0 };
  let saved: Crop | undefined;
  let start = 0;
  const output = Fn(() => {
    const result = current.toVar();
    If(amount.greaterThan(0), () => {
      const uv = screenUV.mul(transform.xy).add(transform.zw);
      const old = texture(prior.texture, uv, 0);
      // Leave airborne particles and transparent sky to the moving weather layers.
      const opaque = old.a.min(current.a).greaterThan(0.99);
      If(opaque, () => {
        result.assign(vec4(mix(current.rgb, old.rgb, amount), current.a));
      });
    });
    return result;
  })();
  function end() {
    amount.value = 0;
    saved = undefined;
    prior.setSize(1, 1);
  }
  return {
    output,
    end,
    resize(width: number, extra: number, above: number) {
      crop = { width, extra, above };
    },
    begin(t: number) {
      saved = crop;
      start = t;
      prior.setSize(source.width, source.height);
      renderer.initRenderTarget(prior);
      renderer.copyTextureToTexture(source, prior.texture);
    },
    update(t: number) {
      if (!saved) return;
      const progress = fadeWeight(t - start, 2.8);
      if (progress === 1) return end();
      transform.value.copy(priorUV(saved, crop));
      amount.value = 1 - progress;
    },
    dispose: () => prior.dispose(),
  };
}
