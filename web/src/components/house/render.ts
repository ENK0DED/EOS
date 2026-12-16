/** WebGPU rendering for a live canvas or a batch of cached stills. */
import {
  type NodeFrame,
  PerspectiveCamera,
  PCFShadowMap,
  PMREMGenerator,
  Renderer,
  RenderPipeline,
  Scene,
  StandardNodeLibrary,
  Vector3,
  WebGPUBackend,
} from "three/webgpu";
import { SkyMesh } from "three/addons/objects/SkyMesh.js";
import { layout } from "./layout";
import type { HomeView } from "./view";
export type { HomeView } from "./view";
import { mrt, normalView, output, pass, vec4 } from "three/tsl";
import SSGINode from "three/addons/tsl/display/SSGINode.js";
import { ao } from "three/addons/tsl/display/GTAONode.js";
import { model } from "./scene";
import { createAtmosphere } from "./atmosphere";
import { gardenActive } from "./garden";
import type { Orbit, Inspector } from "./orbit";
import { surfaceChange, surfaceFade } from "./surfaces";
import { FrameBudget } from "./budget";

// The camera and buildings are stationary. Reuse diffuse bounce and occlusion
// between changes of projection, weather, lighting or architecture.
class IndirectLight extends SSGINode {
  dirty = true;
  override updateBefore(frame: NodeFrame): boolean | undefined {
    if (!this.dirty) return;
    super.updateBefore(frame);
    this.dirty = false;
  }
}

function capture(canvas: HTMLCanvasElement) {
  const image = document.createElement("canvas");
  image.width = canvas.width;
  image.height = canvas.height;
  const pixels = image.getContext("2d", { willReadFrequently: true });
  if (!pixels) return;
  pixels.drawImage(canvas, 0, 0);
  // A lost device can return a transparent frame. The house always covers the center.
  if (!pixels.getImageData(image.width / 2, image.height / 2, 1, 1).data[3]) return;
  const frame = image.toDataURL("image/webp", 0.97);
  return frame === "data:," ? undefined : frame;
}

async function createRenderer(live = false, inspect = false) {
  // Select the backend explicitly so Three.js cannot silently fall back to WebGL.
  const renderer = new Renderer(new WebGPUBackend(), { alpha: true, antialias: true });
  renderer.library = new StandardNodeLibrary();
  await renderer.init();
  renderer.setSize(900, 720, false);
  renderer.setClearColor(0, 0);
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = PCFShadowMap;
  const camera = new PerspectiveCamera(22.9, 1.25, 1, 130);

  const scene = new Scene();
  // Capture the atmospheric sky from every direction. Only its radiance reaches
  // the house. The scene viewed by the dashboard camera has no background.
  const atmosphere = new Scene();
  const sky = new SkyMesh();
  sky.scale.setScalar(800);
  sky.showSunDisc.value = false;
  sky.cloudSpeed.value = live ? 0.000033 : 0;
  sky.cloudScale.value = 0.003;
  atmosphere.add(sky);
  const pmrem = new PMREMGenerator(renderer);
  let environment: ReturnType<typeof pmrem.fromScene> | undefined;
  const scenePass = pass(scene, camera);
  scenePass.setMRT(mrt({ output, normal: normalView }));
  const raw = scenePass.getTextureNode();
  const surfaces = live ? surfaceFade(renderer, scenePass.getTexture("output"), raw) : undefined;
  const color = surfaces?.output ?? raw;
  const depth = scenePass.getTextureNode("depth");
  const normals = scenePass.getTextureNode("normal");
  // Three's SSGI pass also computes ambient occlusion. Its second target
  // needs an optional texture format, so use GTAO alone on other adapters.
  const shade = renderer.hasFeature("rg11b10ufloat-renderable")
    ? new IndirectLight(raw, depth, normals, camera)
    : ao(depth, normals, camera);
  let radiance;
  if (shade instanceof IndirectLight) {
    shade.useTemporalFiltering = false;
    shade.resolutionScale = inspect ? 0.9 : live ? 0.62 : 0.78;
    shade.sliceCount.value = 3;
    shade.stepCount.value = 7;
    shade.radius.value = 2.8;
    shade.thickness.value = 0.44;
    shade.useScreenSpaceSampling.value = false;
    shade.aoIntensity.value = 1.35;
    shade.giIntensity.value = 1.65;
    const indirect = shade.getGINode().rgb.mul(color.rgb.clamp(0, 1));
    radiance = color.rgb.mul(shade.getAONode().r).add(indirect);
  } else {
    shade.resolutionScale = 0.58;
    shade.radius.value = 1.18;
    shade.scale.value = 1.56;
    shade.samples.value = live ? 6 : 12;
    radiance = color.rgb.mul(shade.getTextureNode().r);
  }
  const air = createAtmosphere(vec4(radiance, color.a), depth, camera, live);
  const pipeline = new RenderPipeline(renderer, air.output);

  let home: ReturnType<typeof model> | undefined;
  let probeTime = 0;
  let lastPose: Orbit | undefined;
  function probe() {
    if (!home) return;
    if (shade instanceof IndirectLight) shade.dirty = true;
    atmosphere.add(home.outside);
    try {
      environment = pmrem.fromScene(atmosphere, 0, 0.1, 1000, {
        size: 128,
        position: new Vector3(home.plan.homeX + 2.4, 2.45, 6.5),
        renderTarget: environment,
      });
      home.glass.envMap = environment.texture;
      home.glass.envMapIntensity = home.plan.night ? 0.29 : 0.16;
      home.reflectDriveway();
      if (home.layer.water) home.layer.water.envMap = environment.texture;
      scene.environment = environment.texture;
    } finally {
      home.plot.add(home.outside);
    }
  }
  function invalidate() {
    if (shade instanceof IndirectLight) shade.dirty = true;
  }
  function prepare(view: HomeView, t = 0) {
    const plan = layout(view, inspect);
    invalidate();
    const { night, weather, lighting, shape } = plan;
    const previousAltitude = home?.plan.lighting?.altitude;
    const sun = sky.sunPosition.value;
    const [x, y, z] = lighting?.sun ?? [-9, night ? -2.2 : 14, 8];
    const moved = sun.x !== x || sun.y !== y || sun.z !== z;
    sun.set(x, y, z);
    if (home?.update(plan)) {
      // Below nautical twilight the sky is dark. Keep moving the dim key
      // light without taking another environment capture for every clock tick.
      const dark =
        lighting &&
        lighting.altitude <= -12 &&
        previousAltitude !== undefined &&
        previousAltitude <= -12;
      if (moved && !dark) {
        probeTime = t;
        probe();
      }
      return;
    }
    const previous = home;
    surfaces?.end();
    const tall = shape === "apartment" || shape === "castle";
    camera.position.set(40, 31.7, 36);
    if (tall) camera.position.multiplyScalar(1.045);
    camera.lookAt(0, tall ? 2.08 : 1.72, 0);
    sky.turbidity.value = 2.5 + 6 * weather.fog;
    sky.cloudCoverage.value = weather.clouds;
    sky.cloudDensity.value = 0.75;
    home = model(plan, live, inspect);
    if (
      live &&
      previous &&
      previous.plan.shape === shape &&
      JSON.stringify(previous.plan.weather) !== JSON.stringify(weather)
    ) {
      if (surfaceChange(previous.plan.weather, weather)) surfaces?.begin(t);
      home.crossFade(previous.layer, t);
    }
    previous?.dispose(home.plot);
    probeTime = t;
    probe();
    scene.environmentIntensity = night ? 0.16 : weather.storm ? 0.022 : 0.064;
    scene.clear().add(home.plot);
  }
  return {
    renderer,
    prepare,
    get changing() {
      return home?.changing;
    },
    active(t: number) {
      return !!home && (home.changing || gardenActive(t, home.plan));
    },
    orbit(controls: Inspector, pose: Orbit) {
      if (pose !== lastPose) surfaces?.end();
      lastPose = pose;
      const tall = home?.plan.shape === "apartment" || home?.plan.shape === "castle";
      const target = tall ? 2.08 : 1.72;
      camera.position.setFromSphericalCoords(
        tall ? 64.45 : 61.61,
        Math.PI / 2 - pose.elevation,
        pose.bearing,
      );
      camera.position.y += target;
      camera.lookAt(0, target, 0);
      camera.zoom = pose.zoom;
      camera.setViewOffset(1000, 800, -pose.x * 1000, -pose.y * 800, 1000, 800);
      camera.updateMatrixWorld();
      controls.project((xyz) => {
        const v = new Vector3(...xyz).project(camera);
        return [(v.x + 1) / 2, (1 - v.y) / 2];
      });
      invalidate();
    },
    resize(width: number, extra: number, above: number) {
      surfaces?.resize(width, extra, above);
      if (shade instanceof IndirectLight) shade.dirty = true;
      camera.setViewOffset(
        width,
        width * 0.8,
        -extra,
        -above,
        width + 2 * extra,
        width * 0.8 + above,
      );
      renderer.setSize(width + 2 * extra, Math.round(width * 0.8) + above, false);
    },
    draw(view: HomeView) {
      prepare(view);
      if (home) air.update(home.plan, 0);
      pipeline.render();
      return capture(renderer.domElement);
    },
    tick(t: number) {
      if (!home) return;
      if (t - probeTime >= 15 && home.plan.weather.clouds > 0.15) {
        probeTime = t;
        probe();
      }
      surfaces?.update(t);
      air.update(home.tick(t), t);
      pipeline.render();
    },
    dispose() {
      home?.dispose();
      sky.geometry.dispose();
      sky.material.dispose();
      environment?.dispose();
      pmrem.dispose();
      pipeline.dispose();
      surfaces?.dispose();
      air.dispose();
      shade.dispose();
      scenePass.dispose();
      return renderer.dispose();
    },
  };
}

// The gallery can clone a frame after the GPU device is released. Bound the
// cache even when a tab stays open through many changes of weather.
const frames = new Map<string, string>();
const pending = new Map<
  string,
  { view: HomeView; width: number; frame: PromiseWithResolvers<string | undefined> }
>();

async function drawViews() {
  let studio: Awaited<ReturnType<typeof createRenderer>> | undefined;
  try {
    studio = await createRenderer();
    for (const [key, { view, width, frame }] of pending) {
      if (studio.renderer.domElement.width !== width) studio.resize(width, 0, 0);
      const image = studio.draw(view);
      if (image) {
        frames.set(key, image);
        if (frames.size > 12) frames.delete(frames.keys().next().value!);
      }
      frame.resolve(image);
      pending.delete(key);
      // Three.js updates shadows and postprocessing once per animation frame.
      if (pending.size) await new Promise(requestAnimationFrame);
    }
  } catch (error) {
    for (const { frame } of pending.values()) frame.reject(error);
    pending.clear();
  } finally {
    await studio?.dispose();
  }
}

export async function renderHome(view: HomeView, width = 900) {
  const key = JSON.stringify([view, width]);
  const cached = frames.get(key);
  if (cached) return cached;
  const queued = pending.get(key);
  if (queued) return queued.frame.promise;
  const frame = Promise.withResolvers<string | undefined>();
  pending.set(key, { view, width, frame });
  if (pending.size === 1) void drawViews();
  return frame.promise;
}

// Wait for the previous submission before scheduling another. An inspector in
// still mode wakes only for a camera, data or size change.
export async function animateHome(
  host: HTMLElement,
  read: () => HomeView,
  weatherFrame: HTMLElement | null | undefined,
  signal: AbortSignal,
  ready: () => void,
  failed: () => void,
  inspection?: Inspector,
) {
  const engine = await createRenderer(!inspection?.still, !!inspection);
  if (signal.aborted) {
    await engine.dispose();
    return;
  }
  const { renderer } = engine;
  const canvas = renderer.domElement;
  const queue = (renderer.backend as WebGPUBackend & { device: GPUDevice }).device.queue;
  const budget = new FrameBudget();
  let timer = 0,
    frame = 0,
    closed = false,
    drawing = false,
    requested = false;
  let size = 0,
    headroom = 0,
    padding = 0,
    elapsed = 0,
    previous = 0;
  let pose: Orbit | undefined;
  let last = "";
  let previousView: HomeView | undefined;
  let topInset = 0;
  function measure() {
    topInset = weatherFrame
      ? host.getBoundingClientRect().top - weatherFrame.getBoundingClientRect().top
      : 0;
  }
  const resize = new ResizeObserver(() => {
    measure();
    invalidate();
  });
  function close() {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    cancelAnimationFrame(frame);
    resize.disconnect();
    canvas.remove();
    signal.removeEventListener("abort", close);
    void engine.dispose();
  }
  function fallback() {
    if (!closed) {
      close();
      failed();
    }
  }
  function invalidate() {
    if (closed) return;
    requested = true;
    if (drawing) return;
    clearTimeout(timer);
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(draw);
  }
  function schedule(start: number, wait: number) {
    const tick = () => {
      if (closed) return;
      if (performance.now() - start < wait - 1.6) frame = requestAnimationFrame(tick);
      else void draw();
    };
    const remaining = wait - (performance.now() - start);
    if (remaining > 18)
      timer = window.setTimeout(() => {
        frame = requestAnimationFrame(tick);
      }, remaining - 15);
    else frame = requestAnimationFrame(tick);
  }
  signal.addEventListener("abort", close, { once: true });
  renderer.onDeviceLost = fallback;
  measure();
  resize.observe(host);
  if (weatherFrame) resize.observe(weatherFrame);
  async function draw() {
    if (closed) return;
    requested = false;
    drawing = true;
    try {
      const started = performance.now();
      if (previous && !inspection?.still) elapsed += Math.min(0.5, (started - previous) / 1000);
      previous = started;
      let view = read();
      let key = JSON.stringify(view);
      // A raw attachment already contains the target snow cover. Finish its
      // blend before sampling it again. The next frame reads the latest
      // forecast, so intermediate selections don't accumulate in a queue.
      if (
        engine.changing &&
        previousView &&
        key !== last &&
        previousView.design?.shape === view.design?.shape
      ) {
        // Let equipment and paint change immediately, without advancing weather.
        view = { ...view, weather: previousView.weather };
        key = JSON.stringify(view);
      }
      const changed = key !== last;
      if (changed) {
        engine.prepare(view, elapsed);
        previousView = view;
        last = key;
      }
      const weather = view.weather;
      const moving = !!weather && weather.precipitation !== "none";
      const full = weatherFrame && (moving || !!weather?.fog || engine.changing);
      const visible = Math.min(host.clientWidth, host.clientHeight * 1.25);
      const density = Math.min(2, window.devicePixelRatio || 1) * (inspection ? 1.52 : 1.25);
      const limit = inspection ? 1560 : 820;
      const width = Math.max(
        200,
        Math.round((Math.min(limit, visible * density) * budget.scale) / 10) * 10,
      );
      // The top readings on narrow screens sit above the house. Extend only
      // the weather viewport into this space, preserving the camera crop.
      const offset = full ? topInset + (host.clientHeight - visible * 0.8) / 2 : 0;
      const above = Math.round(width * Math.min(0.5, Math.max(0, offset) / Math.max(1, visible)));
      const pad = full ? Math.round(width * 0.32) : 0;
      const resized = width !== size || headroom !== above || padding !== pad;
      if (resized) {
        headroom = above;
        padding = pad;
        size = width;
        engine.resize(width, pad, above);
      }
      canvas.style.width = String((visible * canvas.width) / width) + "px";
      canvas.style.marginBottom = String((above * visible) / width) + "px";
      // ResizeObserver also delivers the initial size after the first synchronous draw.
      if (inspection) {
        const nextPose = inspection.pose();
        const redraw = resized || changed || pose !== nextPose;
        if (redraw) {
          pose = nextPose;
          engine.orbit(inspection, pose);
        } else if (inspection.still) {
          drawing = false;
          return;
        }
      }
      engine.tick(elapsed);
      if (!canvas.isConnected) {
        // A restored close-up can legitimately have transparent sky at the centre.
        if (!pose?.x && !pose?.y) {
          const check = document.createElement("canvas").getContext("2d");
          if (!check) {
            fallback();
            return;
          }
          check.drawImage(
            canvas,
            Math.floor(canvas.width / 2),
            Math.floor((canvas.height + above) / 2),
            1,
            1,
            0,
            0,
            1,
            1,
          );
          if (!check.getImageData(0, 0, 1, 1).data[3]) {
            fallback();
            return;
          }
        }
        host.append(canvas);
        ready();
      }
      await queue.onSubmittedWorkDone();
      if (closed) return;
      drawing = false;
      if (requested) return invalidate();
      if (inspection?.still) return;
      if (!changed && !resized) budget.record(performance.now() - started);
      const busy = moving || !!view.fan || (weather?.wind ?? 0) > 0.16 || engine.active(elapsed);
      schedule(started, budget.delay(busy, !!weather?.fog, !!view.night));
    } catch {
      fallback();
    }
  }
  void draw();
  return invalidate;
}
