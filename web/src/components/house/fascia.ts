/** Wrap bumper inserts and lights around the same body in WebGPU and SVG. */
import { mix, stations, type PatchPoint, type Profile } from "./profiles";
import type { Point } from "./parts";

type Finish = "trim" | "rubber" | "alloy" | "lens" | "tail";
type Panel = { finish: Finish; rows: number; columns: number; sample: PatchPoint; flip: boolean };
type Bead = { finish: Finish; points: Point[]; radius: number };

export function fascia(p: Profile, end: number) {
  const panels: Panel[] = [];
  const beads: Bead[] = [];
  const panel = (finish: Finish, rows: number, columns: number, sample: PatchPoint, sign = 1) =>
    panels.push({ finish, rows, columns, sample, flip: end * sign < 0 });
  const line = (finish: Finish, steps: number, get: (t: number) => Point, radius: number) =>
    beads.push({ finish, points: stations(steps, get), radius });
  const face = (x: number, v: number, lift: number) => p.face(end, x, v, lift);
  const nose = end > 0;
  // Keep the bracket tangent to the central fold or insert.
  const [level, clearance] = p.plate[nose ? "front" : "rear"];
  const plate = face(0, level, 0);
  const halfBracket = 0.07 / (face(0, 1, 0)[1] - face(0, 0, 0)[1]);
  plate[2] =
    end *
    Math.max(
      ...stations(20, (t) => face(0, level + halfBracket * (2 * t - 1), clearance)).map(
        (point) => end * point[2],
      ),
    );
  const side = (sign: number, start: number, reach: number, u: number, v: number, lift: number) => {
    // At u = 3/4 the lens reaches the corner. Blend the offset towards the
    // flank so there is no seam where the two body surfaces meet.
    if (u > 0.75) {
      const point = p.side(
        sign,
        end * (1 - 4 * (u - 0.75) * reach),
        v,
        p.squareLampReturn ? 0 : lift,
      );
      if (p.squareLampReturn) point[0] += sign * lift;
      return point;
    }
    const q = u / 0.75;
    const point = face(sign * mix(start, 1, q), v, lift * (1 - q ** 6));
    point[0] += sign * lift * q ** 6;
    return point;
  };

  function bonnetSeam(sign: number) {
    line("trim", 13, (t) => p.bonnetSeam(sign, t), 0.005);
  }

  // Lift both axes as the lamp rounds the shoulder. A purely lateral
  // offset would pull the lens back through the curved nose.
  function cornerLens(
    sign: number,
    start: number,
    reach: number,
    u: number,
    y: number,
    lift: number,
  ) {
    const point = side(sign, start, reach, u, y, 0);
    point[0] += sign * lift * Math.min(1, (u / 0.75) ** 6);
    point[2] += lift * Math.min(1, 4 * (1 - u));
    return point;
  }

  // Both lamps turn back onto the fender.
  // The return shares its front edge with the face and its outer edge
  // with the flank, including the small offsets above the bodywork.
  function headlamp(sign: number, ioniq: boolean) {
    const start = ioniq ? 0.462 : 0.636;
    const reach = ioniq ? 0.16 : 0.228;
    const light = (u: number, v: number, lift: number) => {
      const arc = Math.sin(Math.PI * u);
      const depth = ioniq
        ? 0.026 + 0.192 * arc ** 0.57
        : 0.014 + 0.177 * (1 - u ** 6) * (1 - 0.49 * (1 - u) ** 12);
      const height = 1 - depth * (1 - v);
      return ioniq
        ? cornerLens(sign, start, reach, u, height, lift)
        : side(sign, start, reach, u, height, lift);
    };
    panel("trim", 16, 3, (u, v) => light(u, v, 0.012), sign);
    panel(
      "trim",
      12,
      4,
      (u, v) => {
        if (v === 0) return light(0.75 * u, 1, 0.012);
        if (u === 1) return light(0.75 + 0.25 * v, 1, 0.012);
        const depth = 0.032 + 0.968 * (ioniq ? u ** 1.98 : u ** 5.2);
        const t = 1 - reach * v * depth;
        const point = p.deck(t, sign * mix(start, 1, u), 0.007 * v * (1 - u ** 6));
        point[0] += sign * 0.012 * u ** 6;
        point[2] += 0.012 * (1 - v) * (ioniq ? 1 : 1 - u ** 6);
        return point;
      },
      sign,
    );

    if (ioniq) {
      // Two projectors over two distinct banks of six by two pixels.
      // Flat cells keep the gaps square and cost two triangles apiece.
      for (const bank of [0.147, 0.437]) {
        const projector = (u: number, v: number, lift: number) =>
          light(bank + 0.054 + 0.168 * u, 0.552 + 0.076 * (2 * u - 1) ** 2 + 0.268 * v, lift);
        panel("rubber", 4, 2, (u, v) => projector(u, v, 0.018), sign);
        panel("lens", 4, 2, (u, v) => projector(0.113 + 0.774 * u, 0.129 + 0.719 * v, 0.023), sign);
        for (let i = 0; i < 6; i++) {
          for (const row of [0.066, 0.258]) {
            panel(
              "lens",
              1,
              1,
              (u, v) =>
                light(
                  bank + 0.044 * i + 0.035 * u + 0.026 * (row + 0.16 * v),
                  row + 0.16 * v,
                  0.024,
                ),
              sign,
            );
          }
        }
      }
      panel("alloy", 4, 2, (u, v) => light(0.768 + 0.221 * u, 0.087 + 0.714 * v, 0.019), sign);
    } else {
      // Recessed projectors and paired running lights. The outer reflector
      // continues around the fender below the rising bonnet shut line.
      panel("alloy", 4, 2, (u, v) => light(0.759 + 0.18 * u, 0.33 + 0.345 * v, 0.02), sign);
      for (const pivot of [0.267, 0.645]) {
        panel(
          "rubber",
          4,
          2,
          (u, v) => light(pivot - 0.238 + 0.22 * u, 0.173 + 0.65 * v, 0.018),
          sign,
        );
        line("alloy", 4, (t) => light(pivot - 0.19 + 0.122 * t, 0.412, 0.024), 0.011);
        line(
          "lens",
          6,
          (t) => light(pivot - 0.036 * (1 - t) ** 9 + 0.068 * t ** 4, 0.071 + 0.852 * t, 0.028),
          0.012,
        );
      }
    }
  }

  function id3Nose() {
    // A single bar splits the air inlet. The bottom corners kick upward
    // towards the two separate air curtains.
    const inlet = (u: number, v: number, lift: number) => {
      const x = 2 * u - 1;
      const span = 0.872 - 0.063 * (2 * v - 1) ** 4;
      return face(x * span, 0.09 + 0.226 * v + (0.092 - 0.059 * v) * x ** 6, lift);
    };
    panel("rubber", 20, 6, (u, v) => inlet(u, v, 0.011));
    line("trim", 20, (u) => inlet(u, 0.448, 0.021), 0.013);
    line("alloy", 20, (u) => inlet(u, 0, 0.021), 0.011);
    panel("trim", 20, 2, (u, v) => face(2 * u - 1, 0.042 * v, 0.009));
    panel("rubber", 12, 2, (u, v) => face((2 * u - 1) * 0.469, 0.912 + 0.084 * v, 0.01));
    line("lens", 12, (u) => face((2 * u - 1) * 0.457, 0.949, 0.022), 0.008);

    for (const sign of [-1, 1]) {
      panel(
        "rubber",
        2,
        8,
        (u, v) =>
          face(
            sign * (0.952 - 0.073 * v + 0.052 * (u - 0.5) * (1 - (2 * v - 1) ** 8 * 0.72)),
            0.148 + 0.47 * v,
            0.014,
          ),
        sign,
      );
      bonnetSeam(sign);
      // The bright upper brow sweeps back onto the bonnet. Its end
      // follows the same seam as the deep eye on the front wing.
      const start = 0.434;
      const reach = 0.206;
      const eye = (u: number, v: number, lift: number) => {
        const depth = 0.082 + 0.164 * Math.sin(Math.PI * u) ** 0.69;
        return side(sign, start, reach, u, 1 - depth * (1 - v), lift);
      };
      const brow = (u: number, v: number, lift: number) => {
        const t = 1 - reach * v * (0.021 + 0.979 * u ** 3.42);
        const point = p.deck(t, sign * mix(start, 1, u), lift * v * (1 - u ** 6));
        point[0] += sign * lift * u ** 6;
        point[2] += lift * (1 - v) * (1 - u ** 6);
        return point;
      };
      panel("rubber", 24, 4, (u, v) => eye(u, v, 0.012), sign);
      panel("rubber", 12, 6, (u, v) => brow(u, v, 0.012), sign);
      line(
        "lens",
        18,
        (u) => {
          const point = brow(u, 0.37 + 0.63 * u ** 4, 0.019);
          point[1] -= 0.022 * (1 - u) ** 9;
          return point;
        },
        0.009,
      );
      line("lens", 24, (u) => eye(u, 0.142 + 0.858 * u ** 11 + 0.31 * (1 - u) ** 8, 0.019), 0.011);
      // The projector has a silver bezel and a stippled outer reflector.
      panel("trim", 16, 3, (u, v) => eye(0.077 + 0.877 * u, 0.174 + 0.739 * v, 0.019), sign);
      const projector = (u: number, v: number, scale: number) => {
        const x = (2 * u - 1) * (1 - 0.38 * (2 * v - 1) ** 4);
        return eye(
          0.538 + 0.113 * scale * x,
          0.578 + 0.638 * (v - 0.5) * scale,
          0.037 - 0.013 * scale,
        );
      };
      panel("alloy", 4, 6, (u, v) => projector(u, v, 1), sign);
      panel("trim", 4, 6, (u, v) => projector(u, v, 0.766), sign);
      panel("lens", 2, 1, (u, v) => projector(u, 0.48 + 0.5 * v, 0.555), sign);
      for (let i = 0; i < 4; i++)
        for (let j = 0; j < 2; j++)
          panel(
            "alloy",
            1,
            1,
            (u, v) =>
              eye(0.674 + 0.043 * i + 0.018 * u + 0.01 * j, 0.417 + 0.26 * j + 0.114 * v, 0.024),
            sign,
          );
    }
  }

  function id3Tail() {
    // The glass continues down into a black, tapered hatch. The plate
    // stays in a separate painted recess, above a dark lower valance.
    const hatchPanel = (u: number, v: number) => {
      const x = 2 * u - 1;
      const span = 0.628 + 0.287 * (1 - (1 - v) ** 3);
      return face(x * span, 0.536 + 0.464 * v + 0.042 * x ** 6 * (1 - v), 0.013);
    };
    panel("trim", 20, 10, hatchPanel);
    line("rubber", 20, (u) => hatchPanel(u, 0), 0.007);
    const valance = (u: number, v: number, lift: number) =>
      face((2 * u - 1) * (1 - 0.376 * v ** 1.21), 0.174 * v, lift);
    panel("rubber", 20, 6, (u, v) => valance(u, v, 0.013));
    line("trim", 20, (u) => valance(0.061 + 0.878 * u, 0.087, 0.024), 0.024);

    for (const sign of [-1, 1]) {
      const reflector = (u: number, v: number, lift: number) =>
        side(
          sign,
          0.659,
          0.084,
          u,
          0.112 + 0.067 * (v - 0.5) * (1 - 0.813 * (2 * u - 1) ** 4),
          lift,
        );
      panel("rubber", 12, 2, (u, v) => reflector(u, v, 0.015), sign);
      panel("tail", 8, 1, (u, v) => reflector(0.24 + 0.671 * u, 0.225 + 0.52 * v, 0.022), sign);

      // Two-part clusters. The upper blade crosses the hatch seam, the
      // lower blade and reversing light wrap onto the rear quarter.
      const brake = (u: number, v: number, lift: number) => {
        const height = 0.071 + 0.125 * Math.min(1, Math.max(0, (u - 0.27) * 5));
        const rise = 0.978 - 0.064 * Math.max(0, 4 * u - 3);
        return side(
          sign,
          0.318,
          0.169,
          u - 0.025 * (1 - v) * u ** 12,
          rise - height * (1 - v),
          lift,
        );
      };
      panel("rubber", 20, 4, (u, v) => brake(u, v, 0.014), sign);
      panel(
        "tail",
        10,
        2,
        (u, v) => brake(0.03 + 0.387 * u, 0.894 - (1 - v) * (0.53 - 0.32 * u ** 4), 0.022),
        sign,
      );
      panel("tail", 14, 2, (u, v) => brake(0.436 + 0.547 * u, 0.656 + 0.263 * v, 0.023), sign);
      panel("tail", 12, 2, (u, v) => brake(0.479 + 0.49 * u, 0.087 + 0.202 * v, 0.023), sign);
      line("alloy", 5, (t) => brake(0.49 + 0.204 * t, 0.47, 0.023), 0.009);
    }
  }

  function ioniqNose() {
    // Narrow sensor belt over the two shutters and the upright air curtains.
    panel("trim", 20, 6, (u, v) => face((2 * u - 1) * 0.826, 0.04 + 0.285 * v, 0.012));
    panel("rubber", 16, 3, (u, v) => face((2 * u - 1) * 0.801, 0.241 + 0.079 * v, 0.018));
    line(
      "alloy",
      20,
      (t) => {
        const x = 2 * t - 1;
        const point = face(x, 0.045 + 0.021 * x ** 6, 0.024 * (1 - x ** 6));
        point[0] += 0.011 * x ** 7;
        return point;
      },
      0.009,
    );
    for (const sign of [-1, 1]) {
      panel(
        "rubber",
        24,
        2,
        (u, v) => {
          // Keep the belt level while the wing rises behind the headlamp.
          const reach = 0.118;
          const t = 1 - reach * Math.max(0, 4 * u - 3);
          const level = (0.528 + 0.044 * v - p.base(t)) / (p.waist(t) - p.base(t));
          return side(sign, 0, reach, u, level, 0.015);
        },
        sign,
      );
      panel(
        "rubber",
        8,
        2,
        (u, v) => face(sign * (0.024 + 0.575 * u), 0.084 + 0.129 * v, 0.019),
        sign,
      );
      panel(
        "rubber",
        4,
        8,
        (u, v) => face(sign * (0.81 + u * (0.186 - 0.134 * v ** 2)), 0.095 + 0.471 * v, 0.017),
        sign,
      );
      line("alloy", 9, (t) => face(sign * (0.83 - 0.043 * t), 0.057 + 0.512 * t, 0.025), 0.01);
      panel(
        "alloy",
        6,
        1,
        (u, v) => p.side(sign, 1 - 0.102 * u, 0.036 + (0.036 + 0.038 * u) * v, 0.011),
        sign,
      );
    }
    upperLamps("pixel");
  }

  function touringNose() {
    // The intake widens to a bevel immediately below the twin grilles.
    const intake = (u: number, v: number, lift: number) =>
      face((2 * u - 1) * (0.598 + 0.337 * v - 0.134 * v ** 10), 0.048 + 0.542 * v, lift);
    panel("trim", 20, 10, (u, v) => intake(u, v, 0.012));
    panel("rubber", 18, 5, (u, v) => intake(0.055 + 0.89 * u, 0.046 + 0.546 * v, 0.019));
    for (let rib = -2; rib <= 2; rib++) {
      line("trim", 3, (v) => intake(0.5 + 0.128 * rib, 0.062 + 0.222 * v, 0.028), 0.009);
    }
    for (const sign of [-1, 1]) {
      // Outboard air curtain turns past the bumper corner onto the flank.
      const duct = (u: number, v: number, lift: number) =>
        side(
          sign,
          0.82 + 0.096 * v,
          0.067,
          u,
          0.144 - 0.051 * Math.sin(Math.PI * u) + (0.278 + 0.163 * Math.sin(Math.PI * u)) * v,
          lift,
        );
      panel("rubber", 8, 6, (u, v) => duct(u, v, 0.015), sign);
      panel(
        "trim",
        4,
        3,
        (u, v) => duct(0.096 + 0.603 * u, 0.044 + 0.291 * v * (1 - 0.85 * u), 0.022),
        sign,
      );
      line(
        "trim",
        6,
        (t) => face(sign * (0.469 + 0.274 * t ** 1.56), 0.062 + 0.371 * t, 0.028),
        0.017,
      );

      // Narrow waist at the centre, rounded outer corners and a shorter
      // lower edge. Keep the vertical ribs inside the bright perimeter.
      const kidney = (u: number, v: number, lift: number) => {
        const inner = 0.012 + 0.055 * (2 * v - 1) ** 10;
        const outer = 0.424 + 0.199 * (1 - (1 - v) ** 3.3) - 0.092 * v ** 9;
        const rise = 0.029 * (1 - u) ** 7 + 0.021 * u ** 7;
        return face(sign * mix(inner, outer, u), 0.483 + rise + v * (0.493 - 2 * rise), lift);
      };
      panel("rubber", 10, 12, (u, v) => kidney(u, v, 0.019), sign);
      for (let i = 1; i < 8; i++) {
        const top = 0.937 - 0.045 * (i / 7) ** 8;
        const bottom = 0.521 + 0.127 * (i / 7) ** 8;
        panel(
          "trim",
          1,
          8,
          (u, v) => face(sign * (0.077 * i + 0.016 * u), mix(bottom, top, v), 0.028),
          sign,
        );
      }
      for (const edge of [0, 1]) {
        line("alloy", 8, (t) => kidney(t, edge, 0.031), 0.01);
        line("alloy", 12, (t) => kidney(edge, t, 0.031), 0.01);
      }
    }
    upperLamps("split");
  }

  function rearSkirt(height: number, reach: number, taper: number, columns: number) {
    for (const sign of [-1, 1]) {
      panel(
        "rubber",
        16,
        columns,
        (u, v) => {
          const drop = taper * Math.max(0, 4 * u - 3);
          return side(sign, 0, reach, u, height * (1 - drop) * v, 0.013);
        },
        sign,
      );
    }
  }

  function ioniqTail() {
    // The pixel ribbon spans the boot, with a pale lower row and a
    // triangular clear return onto each rear quarter.
    const ribbon = (x: number, v: number, lift: number) =>
      face(x, 0.696 + 0.047 * x * x + 0.137 * v, lift);
    panel("rubber", 24, 4, (u, v) => ribbon(2 * u - 1, v, 0.013));
    panel("alloy", 24, 1, (u, v) => ribbon(2 * u - 1, 0.078 + 0.226 * v, 0.023));
    for (let i = 0; i < 56; i++) {
      panel("tail", 1, 1, (u, v) =>
        ribbon((i + 0.08 + 0.84 * u) / 28 - 1, 0.359 + 0.296 * v, 0.025),
      );
    }
    line(
      "trim",
      16,
      (t) => face((t - 0.5) * 1.392, 0.587 + 0.136 * (2 * t - 1) ** 10, 0.012),
      0.006,
    );
    rearSkirt(0.477, 0.151, 0.712, 10);
    line("trim", 20, (t) => face(2 * t - 1, 0.045, 0.027), 0.024);
    for (const sign of [-1, 1]) {
      panel(
        "alloy",
        6,
        2,
        (u, v) => p.side(sign, -1 + 0.181 * u, 0.746 - 0.051 * u + (0.114 - 0.11 * u) * v, 0.011),
        sign,
      );
      line("trim", 5, (t) => p.side(sign, -1 + 0.181 * t, 0.743 - 0.051 * t, 0.013), 0.006);
      panel(
        "trim",
        6,
        3,
        (u, v) => p.side(sign, -1 + 0.149 * u, 0.094 + v * (0.358 - 0.319 * u), 0.021),
        sign,
      );
      // A low plate between diffuser strakes and upright lamp stacks.
      for (const x of [0.431, 0.789, 0.884]) {
        line("trim", 10, (t) => face(sign * x, 0.023 + 0.445 * t, 0.037), 0.019);
        line("alloy", 10, (t) => face(sign * x, 0.046 + 0.411 * t, 0.054), 0.005);
      }
      for (let i = 0; i < 6; i++) {
        panel(
          "tail",
          1,
          1,
          (u, v) => face(sign * (0.814 + 0.044 * u), 0.155 + 0.046 * i + 0.036 * v, 0.03),
          sign,
        );
      }
    }
  }

  function touringTail() {
    // The lamps stop either side of the tailgate. The lower bar continues
    // around the corner and turns up into the blade above the wheel.
    line(
      "trim",
      16,
      (t) => face((2 * t - 1) * 0.668, 0.342 + 0.082 * (2 * t - 1) ** 8, 0.007),
      0.005,
    );
    rearSkirt(0.127, 0.222, 0.36, 4);
    for (const sign of [-1, 1]) {
      const brake = (u: number, v: number, lift: number) => {
        const height = 0.139 - 0.123 * (1 - u) ** 10 - 0.094 * u ** 10;
        return side(
          sign,
          0.357,
          0.168,
          u,
          0.768 + 0.033 * u + 0.058 * u ** 8 + height * (v - 0.47),
          lift,
        );
      };
      panel("rubber", 20, 4, (u, v) => brake(u, v, 0.014), sign);
      line("tail", 14, (t) => brake(0.126 + 0.629 * t, 0.719, 0.027), 0.012);
      line("alloy", 14, (t) => brake(0.071 + 0.709 * t, 0.473, 0.024), 0.008);
      line("tail", 20, (t) => brake(0.047 + 0.907 * t, 0.154 + 0.548 * t ** 9, 0.028), 0.014);
      panel(
        "tail",
        4,
        2,
        (u, v) => brake(0.746 + 0.197 * u, 0.182 + 0.464 * u + 0.336 * v, 0.024),
        sign,
      );
      line(
        "trim",
        12,
        (t) =>
          face(
            sign * (0.668 + 0.141 * (1 - (1 - t) ** 1.65)),
            0.424 + 0.576 * t,
            0.007 + 0.026 * Math.sin(Math.PI * t) ** 0.6,
          ),
        0.005,
      );
      const { bumperSeam } = p;
      if (bumperSeam) line("trim", 8, (t) => bumperSeam(sign, t), 0.004);

      // Vertical reflectors sit in the dark outboard diffuser inserts.
      panel(
        "trim",
        6,
        6,
        (u, v) =>
          face(sign * mix(0.553 + 0.216 * v, 0.994 - 0.057 * v, u), 0.117 + 0.247 * v, 0.02),
        sign,
      );
      panel(
        "tail",
        1,
        5,
        (u, v) => face(sign * (0.876 - 0.018 * v + 0.032 * u), 0.135 + 0.198 * v, 0.026),
        sign,
      );
      // The lower diffuser steps up into a bevel under each reflector.
      const bevel = (t: number) => 0.028 + 0.061 * (1 - (2 * t - 1) ** 6);
      panel(
        "trim",
        10,
        2,
        (u, v) => face(sign * (0.48 + 0.452 * u), bevel(u) + 0.047 * v, 0.027),
        sign,
      );
      line("trim", 10, (t) => face(sign * (0.48 + 0.452 * t), bevel(t), 0.032), 0.012);
    }
  }

  function juniperNose() {
    const bottom = 0.09;
    const span = 0.816;
    const opening = (u: number, v: number, lift: number) => {
      const x = 2 * u - 1;
      return face(x * (span - 0.107 * v ** 1.7), bottom + v * 0.232, lift);
    };
    panel("rubber", 20, 3, (u, v) => opening(u, v, 0.011));
    for (let i = 1; i < 4; i++) line("trim", 16, (u) => opening(u, i / 4, 0.017), 0.009);
    for (const sign of [-1, 1]) {
      panel("trim", 10, 2, (u, v) => p.side(sign, 1 - 0.12 * u, v * bottom * (1 - u), 0.014), sign);
    }
    panel("trim", 20, 1, (u, v) => face(2 * u - 1, bottom * v, 0.009));
    line("rubber", 20, (u) => face(2 * u - 1, bottom, 0.014), 0.009);
    const bridge = 0.708;
    const strip = 0.955;
    panel("trim", 16, 2, (u, v) => face((2 * u - 1) * bridge, strip + 0.09 * (v - 0.5), 0.009));
    // The unbroken white centre stops at the two bonnet shut lines.
    panel("lens", 20, 1, (u, v) =>
      face((2 * u - 1) * (bridge - 0.004), strip + (v - 0.5) * 0.047, 0.016),
    );
    for (const sign of [-1, 1]) {
      bonnetSeam(sign);
      // The upper return of each lens lies on the bonnet. It is especially
      // visible when looking down from the dashboard's fixed camera.
      const start = bridge;
      const reach = 0.12;
      const returnLens = (u: number, v: number) => {
        const depth = 0.41 * u ** 2.89;
        const point = p.deck(1 - reach * depth * v, sign * mix(start, 1, u), 0.006);
        point[2] += 0.012 * (1 - v) * (1 - u ** 6);
        return point;
      };
      panel("trim", 12, 3, returnLens, sign);
      const slot = (u: number, v: number): Point => {
        const outside = 0.996 - 0.052 * (1 - v) ** 5;
        const depth = 0.048;
        return face(
          sign * (outside - depth * (1 - u) * (0.27 + 0.73 * Math.sin(Math.PI * 0.81 * v))),
          0.174 + 0.422 * v,
          0.012,
        );
      };
      panel("trim", 3, 8, slot, sign);
      // The brow sweeps up over the fender and pinches into the bonnet.
      const blade = (u: number, v: number, lift: number) => {
        const height = 0.09 + 0.032 * u - 0.114 * u ** 7;
        return side(sign, start, reach, u, 1 - height * (1 - v), lift);
      };
      panel("trim", 16, 3, (u, v) => blade(u, v, 0.01), sign);
      panel("lens", 16, 2, (u, v) => blade(0.012 + 0.984 * u, 0.221 + 0.57 * v, 0.018), sign);
      // A separate dark trapezoid houses the projector above a hooked vent.
      const lower = (u: number, v: number, lift: number) => {
        const x = 0.691 + 0.059 * (1 - v) ** 2;
        const y = 0.556 + 0.091 * v + 0.046 * u * (v - 0.31);
        return cornerLens(sign, x, 0.037, u, y, lift);
      };
      panel("rubber", 12, 4, (u, v) => lower(u, v, 0.012), sign);
      panel("alloy", 8, 2, (u, v) => lower(0.097 + 0.653 * u, 0.131 + 0.129 * v, 0.018), sign);
      panel(
        "lens",
        4,
        4,
        (u, v) => {
          const r = 0.105 - 0.027 * (2 * v - 1) ** 4;
          return lower(0.53 + r * (2 * u - 1), 0.21 + 0.59 * v, 0.024);
        },
        sign,
      );
      line("trim", 6, (t) => face(sign * (0.801 + 0.119 * t), 0.136 + 0.044 * t, 0.012), 0.006);
    }
  }
  function juniperTail() {
    const skirt = 0.356;
    const valance = (u: number, v: number, lift: number) =>
      face((2 * u - 1) * (1 - 0.159 * v ** 2), skirt * v, lift);
    panel("rubber", 20, 7, (u, v) => valance(u, v, 0.014));
    for (const sign of [-1, 1]) {
      // The lower moulding wraps around towards the rear wheel.
      const reach = 1 + (p.axles[0] - p.arch) / p.half;
      panel(
        "rubber",
        16,
        6,
        (u, v) => {
          const s = Math.max(0, 4 * u - 3);
          const edge = 0.169 - 0.063 * s;
          const rise = mix(skirt, edge, Math.min(u / 0.75, 1));
          return side(sign, 0.825, reach, u, rise * v, 0.014);
        },
        sign,
      );
    }
    // The lower diffuser steps up in the middle, below the plate recess.
    panel("trim", 20, 3, (u, v) => {
      const x = 2 * u - 1;
      return face(x * 0.931, 0.012 + v * (0.036 + 0.073 * Math.max(0, 1 - (x / 0.61) ** 6)), 0.023);
    });
    // Compensate for the crown of the hatch so the reflected band reads
    // level from behind. Its ends fade into the dark return at each corner.
    const shelf = (x: number, v: number, lift: number) =>
      face(x, 0.744 + 0.044 * x * x + 0.158 * v, lift);
    panel("rubber", 24, 4, (u, v) => shelf(2 * u - 1, v, 0.012));
    panel("trim", 20, 3, (u, v) =>
      shelf((2 * u - 1) * (0.934 - 0.058 * v ** 3), 0.097 + 0.715 * v, 0.018),
    );
    panel("tail", 28, 2, (u, v) => {
      const x = 2 * u - 1;
      return shelf(0.849 * x, 0.597 + (v - 0.5) * (0.227 - 0.201 * x ** 16), 0.025);
    });
    const seam = 0.376;
    const join = 0.784;
    line(
      "trim",
      20,
      (t) => face((2 * t - 1) * join, seam + 0.019 * (2 * t - 1) ** 6, 0.009),
      0.004,
    );
    for (const sign of [-1, 1]) {
      if (p.rearMarker) {
        panel("rubber", 8, 4, p.rearMarker(sign, false), sign);
        panel("tail", 6, 2, p.rearMarker(sign, true), sign);
      }
      line(
        "trim",
        10,
        (t) => face(sign * (join - 0.022 * t), mix(seam + 0.019, 0.771, t), 0.009),
        0.004,
      );
      line("alloy", 8, (t) => face(sign * (0.666 + 0.263 * t), 0.778 + 0.013 * t, 0.023), 0.006);
      panel(
        "tail",
        6,
        2,
        (u, v) => face(sign * (0.533 + 0.224 * u + 0.03 * v), 0.277 + 0.027 * v, 0.022),
        sign,
      );
    }
  }

  function upperLamps(style: "pixel" | "split") {
    for (const sign of [-1, 1]) {
      bonnetSeam(sign);
      headlamp(sign, style === "pixel");
    }
  }

  const designs = {
    id3: { front: id3Nose, rear: id3Tail },
    ioniq6: { front: ioniqNose, rear: ioniqTail },
    i5: { front: touringNose, rear: touringTail },
    modelY: { front: juniperNose, rear: juniperTail },
  };
  const design = designs[p.fascia];
  if (nose) design.front();
  else design.rear();
  return { panels, beads, plate };
}
