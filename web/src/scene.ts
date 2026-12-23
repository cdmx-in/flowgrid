// The watermill, at night in the dark theme and by day in the light one, drawn on a canvas. Still things are painted once per size; water, wheel
// and smoke are painted every frame. All coordinates are in a 1000 x 800 world.
type G = CanvasRenderingContext2D;

const W = 1000, H = 800, WATER = 640;
const HUB = { x: 645, y: 545, r: 158 };
const LIP = { x: 622, y: 372 };
const TURN = 0.32; // radians a second, clockwise

/** What differs by the theme. By day the page is the sky (none is painted) and the land and water are pale,
 *  so that the picture fades into a light page as it does into a dark one. */
const NIGHT = {
  ridges: ["#27354d", "#18243a", "#0e1829"], pines: ["#08111c", "#0c1726"], river: ["#1d2b44", "#0c1526", "#050a14"],
  streak: "150,180,230", bank: "#0a1019", pool: "rgba(9,17,31,0.95)",
};
const DAY: typeof NIGHT = {
  ridges: ["rgba(126,148,180,0.24)", "rgba(104,128,162,0.30)", "rgba(88,112,146,0.38)"], pines: ["#8a9f99", "#9dafa9"],
  river: ["rgba(140,170,204,0.75)", "rgba(180,200,222,0.45)", "rgba(210,222,236,0)"],
  streak: "255,255,255", bank: "#93a292", pool: "rgba(165,187,212,0.75)",
};

/** The same "random" number for the same index, so the mill looks alike on every visit. */
const rnd = (i: number) => {
  const v = Math.sin(i * 127.1 + 311.7) * 43758.5453;
  return v - Math.floor(v);
};

function fill(g: G, colour: string | CanvasGradient, points: number[]) {
  g.beginPath();
  for (let i = 0; i < points.length; i += 2) g.lineTo(points[i]!, points[i + 1]!);
  g.fillStyle = colour;
  g.fill();
}

function shade(g: G, x0: number, y0: number, x1: number, y1: number, stops: string[]) {
  const s = g.createLinearGradient(x0, y0, x1, y1);
  stops.forEach((c, i) => s.addColorStop(i / (stops.length - 1), c));
  return s;
}

function glow(g: G, x: number, y: number, r: number, inner: string) {
  const s = g.createRadialGradient(x, y, 0, x, y, r);
  s.addColorStop(0, inner);
  s.addColorStop(1, "transparent");
  g.fillStyle = s;
  g.fillRect(x - r, y - r, r * 2, r * 2);
}

/** A squared timber with grain: from one point to another, `t` thick. */
function beam(g: G, x0: number, y0: number, x1: number, y1: number, t: number, tone = 0) {
  g.save();
  g.translate(x0, y0);
  g.rotate(Math.atan2(y1 - y0, x1 - x0));
  const len = Math.hypot(x1 - x0, y1 - y0);
  g.fillStyle = shade(g, 0, -t / 2, 0, t / 2,
    tone ? ["#3a281b", "#24180f", "#120c08"] : ["#6b4a30", "#48301e", "#241810"]);
  g.fillRect(0, -t / 2, len, t);
  g.lineWidth = 0.7;
  for (let i = 0; i < t / 3; i++) {
    g.strokeStyle = i % 2 ? "rgba(255,226,190,0.10)" : "rgba(0,0,0,0.35)";
    const y = -t / 2 + 2 + rnd(i + x0) * (t - 4);
    g.beginPath();
    g.moveTo(rnd(i) * len * 0.3, y);
    g.quadraticCurveTo(len * 0.5, y + (rnd(i + y1) - 0.5) * 3, len * (0.7 + rnd(i + 9) * 0.3), y);
    g.stroke();
  }
  g.restore();
}

function pine(g: G, x: number, base: number, h: number, colour: string) {
  for (let i = 0; i < 7; i++) {
    const top = base - h + (i * h) / 9, half = h * (0.06 + i * 0.033);
    fill(g, colour, [x, top, x + half, top + h * 0.22, x - half, top + h * 0.22]);
  }
}

function stars(g: G, t: number) {
  // Night only: see mill().
  for (let i = 0; i < 110; i++) {
    g.globalAlpha = (0.25 + rnd(i + 2) * 0.6) * (0.75 + 0.25 * Math.sin(t * (0.6 + rnd(i)) + i));
    g.fillStyle = "#dbe6ff";
    g.fillRect(rnd(i * 3) * W, rnd(i * 7) * 330 - 60, 1.4, 1.4);
  }
  g.globalAlpha = 1;
}

/** Sky, moon and the far land. */
function backdrop(g: G, day: boolean) {
  if (!day) night(g);
  const tone = day ? DAY : NIGHT;
  // Ridges fade into the haze the farther they are.
  [[430, 46], [500, 34], [560, 26]].forEach(([y, a], k) => {
    const p = [-1000, WATER, -1000, y!];
    for (let x = -200; x <= 1200; x += 20) {
      p.push(x, y! - Math.sin(x * 0.006 + k * 2) * a! - rnd(x + k) * 7);
    }
    p.push(2000, y!, 2000, WATER);
    fill(g, tone.ridges[k]!, p);
  });
  for (let i = 0; i < 46; i++) {
    const x = i < 20 ? rnd(i) * 130 - 60 : 700 + rnd(i) * 420;
    pine(g, x, 600 + rnd(i + 3) * 44, 70 + rnd(i + 8) * 120, tone.pines[i % 3 ? 0 : 1]!);
  }
}

function night(g: G) {
  g.fillStyle = shade(g, 0, -200, 0, WATER, ["#03060d", "#0a1224", "#1c2a42", "#34415a"]);
  g.fillRect(-1000, -1000, 3000, 1000 + H);
  glow(g, 800, 130, 260, "rgba(170,195,235,0.22)");
  const moon = g.createRadialGradient(788, 118, 4, 800, 130, 44);
  moon.addColorStop(0, "#fbfaf2");
  moon.addColorStop(1, "#c6cbd2");
  g.fillStyle = moon;
  g.beginPath();
  g.arc(800, 130, 42, 0, 7);
  g.fill();
  for (let i = 0; i < 26; i++) {
    g.fillStyle = `rgba(110,122,140,${0.08 + rnd(i) * 0.14})`;
    g.beginPath();
    g.arc(766 + rnd(i + 1) * 68, 96 + rnd(i + 5) * 68, 2 + rnd(i + 9) * 7, 0, 7);
    g.fill();
  }
}

function stones(g: G, x: number, y: number, w: number, h: number) {
  g.fillStyle = "#14161a";
  g.fillRect(x, y, w, h);
  for (let row = 0, top = y; top < y + h; row++) {
    const rowH = 17 + rnd(row) * 9;
    for (let left = x - rnd(row + 4) * 30, i = 0; left < x + w; i++) {
      const sw = 24 + rnd(row * 31 + i) * 34, v = rnd(row * 17 + i * 5);
      const l = Math.max(left, x) + 1.5, r = Math.min(left + sw, x + w) - 1.5;
      const bottom = Math.min(top + rowH, y + h) - 1.5;
      if (r - l > 4 && bottom - top > 4) {
        g.fillStyle = `hsl(${26 + v * 14} ${6 + v * 8}% ${21 + rnd(row + i * 13) * 15}%)`;
        g.beginPath();
        g.roundRect(l, top + 1.5, r - l, bottom - top - 1.5, 4 + v * 4);
        g.fill();
        g.fillStyle = "rgba(255,240,215,0.10)";
        g.fillRect(l + 3, top + 2, r - l - 6, 2);
        g.fillStyle = "rgba(0,0,0,0.35)";
        g.fillRect(l + 2, bottom - 3, r - l - 4, 2.5);
      }
      left += sw;
    }
    top += rowH;
  }
}

function lamp(g: G, x: number, y: number, w: number, h: number) {
  g.fillStyle = "#1a120c";
  g.fillRect(x - 7, y - 7, w + 14, h + 14);
  g.fillStyle = shade(g, 0, y, 0, y + h, ["#ffdf9a", "#f4a94a", "#b96a22"]);
  g.fillRect(x, y, w, h);
  g.fillStyle = "#2a1c10";
  g.fillRect(x + w / 2 - 2, y, 4, h);
  g.fillRect(x, y + h * 0.45, w, 4);
  g.fillStyle = "#3d3a36";
  g.fillRect(x - 11, y + h + 6, w + 22, 8);
  glow(g, x + w / 2, y + h / 2, w * 1.7, "rgba(255,170,70,0.20)");
}

function house(g: G) {
  stones(g, 100, 340, 370, WATER - 340);
  // Chimney, then the gable over it.
  stones(g, 368, 170, 44, 120);
  g.fillStyle = "#2b2825";
  g.fillRect(362, 162, 56, 12);
  fill(g, shade(g, 0, 190, 0, 345, ["#3a2b1f", "#2a1f16"]), [285, 188, 478, 345, 92, 345]);
  for (let x = 110; x < 470; x += 15) {
    const top = 188 + Math.abs(x + 7 - 285) * 0.815;
    g.fillStyle = `rgba(0,0,0,${0.15 + rnd(x) * 0.25})`;
    g.fillRect(x, top, 2, 345 - top);
  }
  beam(g, 92, 345, 478, 345, 15);
  beam(g, 285, 190, 285, 345, 11);
  beam(g, 285, 262, 190, 345, 9);
  beam(g, 285, 262, 380, 345, 9);
  // Shingles, row over row, on both slopes.
  for (const side of [-1, 1]) {
    for (let k = 17; k >= 0; k--) {
      for (let j = 0; j < 3; j++) {
        const f = (k + j * 0.33) / 18;
        const x = 285 + side * f * 232 + side * j * 2, y = 162 + f * 190 + j * 9;
        const v = rnd(k * 7 + j * 3 + side);
        g.fillStyle = `hsl(${214 + v * 18} ${8 + v * 10}% ${13 + v * 12 + (side > 0 ? 4 : 0)}%)`;
        g.beginPath();
        g.roundRect(x - 11, y - 4, 21, 18, [0, 0, 6, 6]);
        g.fill();
        g.fillStyle = "rgba(190,210,245,0.13)";
        g.fillRect(x - 10, y + 12, 19, 1);
      }
    }
    beam(g, 285, 156, 285 + side * 240, 353, 10, 1);
  }
  lamp(g, 150, 392, 52, 66);
  lamp(g, 262, 392, 52, 66);
  lamp(g, 150, 520, 52, 58);
  lamp(g, 264, 256, 42, 40);
  // Door of upright planks.
  g.fillStyle = "#17100a";
  g.beginPath();
  g.roundRect(312, 505, 84, WATER - 505, [42, 42, 0, 0]);
  g.fill();
  for (let i = 0; i < 6; i++) {
    g.fillStyle = `hsl(24 34% ${13 + rnd(i + 40) * 7}%)`;
    g.fillRect(319 + i * 12, 522 + Math.abs(i - 2.5) * 4, 11, WATER - 522 - Math.abs(i - 2.5) * 4);
  }
  g.fillStyle = "#0c0c0e";
  g.fillRect(319, 556, 70, 5);
  g.fillRect(319, 608, 70, 5);
  // Moonlight from the right, shadow toward the left.
  g.fillStyle = shade(g, 100, 0, 470, 0, ["rgba(2,6,16,0.55)", "rgba(2,6,16,0.12)", "rgba(140,170,230,0.10)"]);
  g.fillRect(100, 345, 370, WATER - 345);
  // Trestle and trough bringing the water to the wheel.
  for (const x of [500, 566]) beam(g, x, 372, x, WATER + 20, 14, 1);
  beam(g, 500, 470, 566, 386, 9, 1);
  beam(g, 500, 560, 566, 470, 9, 1);
  beam(g, 468, 370, LIP.x, 382, 20);
  beam(g, 468, 345, LIP.x - 2, 357, 7);
  // The gate, lifted to let the water through.
  beam(g, 508, 306, 508, 374, 9);
  beam(g, 546, 309, 546, 377, 9);
  beam(g, 499, 312, 556, 317, 9);
  beam(g, 527, 298, 527, 350, 5, 1);
  g.fillStyle = "#3a2a1c";
  g.fillRect(512, 322, 30, 28);
}

function wheel(g: G, angle: number) {
  const { x, y, r } = HUB;
  g.save();
  g.translate(x, y);
  // The far side first, a little offset and darker: it gives the wheel its depth.
  for (const [dx, dark] of [[-16, 1], [0, 0]] as const) {
    g.save();
    g.translate(dx, dark ? -6 : 0);
    g.rotate(angle);
    for (let i = 0; i < 8; i++) {
      const a = (i * Math.PI) / 4;
      beam(g, 0, 0, Math.cos(a) * r * 0.88, Math.sin(a) * r * 0.88, 13, dark);
    }
    for (const [at, t] of [[0.94, 20], [0.62, 9]] as const) {
      for (let i = 0; i < 16; i++) {
        const a = (i * Math.PI) / 8, b = a + Math.PI / 8;
        beam(g, Math.cos(a) * r * at, Math.sin(a) * r * at, Math.cos(b) * r * at, Math.sin(b) * r * at, t, dark);
      }
    }
    g.restore();
    if (dark) {
      // Buckets span the two rims.
      for (let i = 0; i < 24; i++) {
        const a = angle + (i * Math.PI) / 12;
        const cx = Math.cos(a) * r, cy = Math.sin(a) * r, tx = -Math.sin(a) * 17, ty = Math.cos(a) * 17;
        fill(g, `hsl(24 30% ${8 + 9 * Math.max(0, -Math.sin(a - 0.6))}%)`,
          [cx - 16, cy - 6, cx, cy, cx + tx, cy + ty, cx - 16 + tx, cy - 6 + ty]);
        beam(g, cx, cy, cx + tx, cy + ty, 6, 0);
      }
    }
  }
  g.strokeStyle = "rgba(170,195,240,0.28)";
  g.lineWidth = 2;
  g.beginPath();
  g.arc(0, 0, r * 0.99, -1.6, 0.3);
  g.stroke();
  const iron = g.createRadialGradient(-6, -6, 2, 0, 0, 24);
  iron.addColorStop(0, "#8b8f98");
  iron.addColorStop(1, "#14161a");
  g.fillStyle = iron;
  g.beginPath();
  g.arc(0, 0, 23, 0, 7);
  g.fill();
  g.rotate(angle);
  g.fillStyle = "#a7abb3";
  for (let i = 0; i < 8; i++) g.fillRect(Math.cos((i * Math.PI) / 4) * 15 - 2, Math.sin((i * Math.PI) / 4) * 15 - 2, 4, 4);
  g.restore();
}

function water(g: G, t: number) {
  g.lineCap = "round";
  // In the trough.
  for (let i = 0; i < 26; i++) {
    const f = (rnd(i) + t * 0.55) % 1;
    g.strokeStyle = `rgba(185,215,255,${0.25 + rnd(i + 2) * 0.4})`;
    g.lineWidth = 1.6;
    g.beginPath();
    g.moveTo(470 + f * 140, 355 + f * 12 + rnd(i + 5) * 6);
    g.lineTo(482 + f * 140, 356 + f * 12 + rnd(i + 5) * 6);
    g.stroke();
  }
  // Falling from the lip onto the wheel, then carried down and thrown off.
  const fall = (i: number, x0: number, y0: number, vx: number, vy: number, life: number, width: number, alpha: number) => {
    const s = ((rnd(i) + t / life) % 1) * life;
    const at = (u: number) => [x0 + vx * u + (rnd(i + 7) - 0.5) * 10, y0 + vy * u + 260 * u * u] as const;
    const [ax, ay] = at(s), [bx, by] = at(Math.max(0, s - 0.035));
    g.strokeStyle = `rgba(205,228,255,${alpha * (1 - s / life)})`;
    g.lineWidth = width;
    g.beginPath();
    g.moveTo(bx, by);
    g.lineTo(ax, ay);
    g.stroke();
  };
  for (let i = 0; i < 190; i++) fall(i, LIP.x, LIP.y - 8 + rnd(i + 1) * 9, 48 + rnd(i + 3) * 46, rnd(i + 4) * 24, 0.46, 1 + rnd(i + 2) * 2.4, 0.9);
  for (let i = 200; i < 320; i++) fall(i, 778 + rnd(i + 1) * 20, 500 + rnd(i + 2) * 90, 6 + rnd(i + 3) * 24, 30 + rnd(i + 4) * 60, 0.5, 1 + rnd(i) * 1.4, 0.55);
}

function river(g: G, t: number, tone: typeof NIGHT) {
  g.fillStyle = shade(g, 0, WATER, 0, H, tone.river);
  g.fillRect(-1000, WATER, 3000, 1000);
  // Broken reflections of the moon and the lit windows.
  for (const [x, colour, width, n] of [[800, "200,215,245", 66, 46], [176, "255,178,84", 46, 20], [288, "255,178,84", 46, 20]] as const) {
    for (let i = 0; i < n; i++) {
      const y = WATER + 6 + (i / n) * 150, wob = Math.sin(t * 1.5 + i * 1.7 + x) * (4 + i * 0.3);
      const half = width * (0.2 + rnd(i + x) * 0.5);
      g.fillStyle = `rgba(${colour},${0.34 * (1 - i / n)})`;
      g.fillRect(x - half + wob, y, half * 2, 2);
    }
  }
  for (let i = 0; i < 150; i++) {
    const y = WATER + 4 + rnd(i + 1) ** 1.5 * 156;
    const x = ((rnd(i) * 1400 + t * (8 + (y - WATER) * 0.25)) % 1400) - 200;
    g.fillStyle = `rgba(${tone.streak},${0.06 + rnd(i + 2) * 0.13})`;
    g.fillRect(x, y, 14 + rnd(i + 3) * 40, 1.3);
  }
  // Foam where the wheel meets the river.
  for (let i = 0; i < 90; i++) {
    const age = (rnd(i) + t * (0.4 + rnd(i + 1) * 0.3)) % 1;
    g.fillStyle = `rgba(215,232,255,${0.5 * (1 - age)})`;
    g.beginPath();
    g.ellipse(600 + rnd(i + 2) * 150 + age * 90, WATER + 6 + rnd(i + 3) * 26, 2 + age * 7, 1 + age * 2, 0, 0, 7);
    g.fill();
  }
}

function air(g: G, t: number) {
  for (let i = 0; i < 16; i++) {
    const age = (i / 16 + t * 0.07) % 1;
    g.globalAlpha = Math.sin(age * Math.PI) * 0.5;
    glow(g, 390 + age * age * 90 + Math.sin(i * 3 + t * 0.6) * 6, 158 - age * 190, 10 + age * 40, "rgba(160,170,190,0.55)");
  }
  g.globalAlpha = 1;
  for (let i = 0; i < 9; i++) {
    const x = ((rnd(i) * 1300 + t * (6 + i)) % 1300) - 150;
    glow(g, x, WATER + rnd(i + 4) * 26, 90 + rnd(i + 2) * 90, "rgba(150,175,215,0.09)");
  }
  glow(g, 690, WATER + 4, 90, "rgba(190,212,250,0.20)");
}

/** Animates the mill on `canvas` until the returned function is called. */
export function mill(canvas: HTMLCanvasElement): () => void {
  const g = canvas.getContext("2d")!;
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const sky = document.createElement("canvas"), built = document.createElement("canvas");
  let scale = 1, left = 0, top = 0, density = 1, frame = 0, clock = 4000, last = performance.now(), day = false;

  const world = (c: G) => c.setTransform(density * scale, 0, 0, density * scale, density * left, density * top);

  const draw = (t: number) => {
    // A frame can land after React has removed the canvas and before the effect is cleaned up.
    if (!canvas.isConnected || !canvas.width) return;
    const tone = day ? DAY : NIGHT;
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, canvas.width, canvas.height); // by day the sky is see-through
    g.drawImage(sky, 0, 0);
    world(g);
    if (!day) stars(g, t);
    river(g, t, tone);
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.drawImage(built, 0, 0);
    world(g);
    wheel(g, t * TURN);
    // The river in front of the foot of the wheel.
    g.save();
    g.translate(HUB.x, HUB.y + HUB.r);
    g.scale(1, 0.34);
    for (let i = 0; i < 2; i++) glow(g, 0, -20, 215, tone.pool);
    g.restore();
    water(g, t);
    air(g, t);
  };

  const paint = () => {
    day = document.documentElement.dataset.theme === "light";
    const w = canvas.clientWidth, h = canvas.clientHeight;
    density = Math.min(devicePixelRatio, 2);
    for (const c of [canvas, sky, built]) {
      c.width = w * density;
      c.height = h * density;
    }
    if (!w || !h) return;
    // A wide, short banner: the wheel and the river, 460 world units tall, with the sky, the ridges and
    // the water running on to both sides (they are drawn from x = -1000 to 2000, so never wider than 3000).
    scale = Math.max(h / 460, w / 3000);
    left = w / 2 - 450 * scale;
    top = h - 700 * scale;
    const s = sky.getContext("2d")!, b = built.getContext("2d")!;
    world(s);
    backdrop(s, day);
    world(b);
    house(b);
    // Bank under the mill.
    fill(b, (day ? DAY : NIGHT).bank, [-200, WATER - 6, 468, WATER - 4, 500, WATER + 22, 420, WATER + 40, -200, WATER + 52]);
    draw(clock / 1000);
  };

  const tick = (ms: number) => {
    // Time stands still while the page rests (see main.tsx), so nothing jumps when it wakes.
    if (!document.documentElement.hasAttribute("data-still")) {
      clock += Math.min(ms - last, 50);
      draw(clock / 1000);
    }
    last = ms;
    frame = requestAnimationFrame(tick);
  };
  const size = new ResizeObserver(paint);
  size.observe(canvas);
  const theme = new MutationObserver(paint);
  theme.observe(document.documentElement, { attributeFilter: ["data-theme"] });
  if (!still) frame = requestAnimationFrame(tick);
  return () => {
    cancelAnimationFrame(frame);
    size.disconnect();
    theme.disconnect();
  };
}
