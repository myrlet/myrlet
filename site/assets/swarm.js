(() => {
  const stage = document.querySelector('.stage');
  const canvas = stage.querySelector('canvas');
  const ctx = canvas.getContext('2d');
  if (!ctx || !window.Path2D) return;
  const replay = document.querySelector('.replay');
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
  const swarm = [];
  const clamp = (n) => Math.min(1, Math.max(0, n));
  let seed = 431;
  function random() {
    seed = (Math.imul(1664525, seed) + 1013904223) >>> 0;
    return seed / 4294967296;
  }

  // Each drawing is a destination for the same ants, never a second cloud.
  const mask = document.createElement('canvas');
  mask.width = mask.height = 450;
  const ink = mask.getContext('2d', { willReadFrequently: true });
  if (!ink) return;
  function sample(draw, stride, isLogo = false) {
    ink.clearRect(0, 0, 450, 450);
    ink.save();
    ink.scale(4.5, 4.5);
    ink.lineCap = 'round';
    ink.lineJoin = 'round';
    draw();
    ink.restore();
    const pixels = ink.getImageData(0, 0, 450, 450).data,
      points = [];
    const inside = (x, y) => pixels[(450 * Math.floor(y) + Math.floor(x)) * 4 + 3] > 128;
    for (let y = 0; y < 450; y += stride)
      for (let x = 0; x < 450; x += stride) {
        if (!inside(x, y)) continue;
        // Keep the natural spacing without moving a destination across an edge or cutout.
        const px = x + (random() - 0.5) * stride,
          py = y + (random() - 0.5) * stride;
        const point = inside(px, py)
          ? { x: px / 450 - 0.5, y: py / 450 - 0.5 }
          : { x: (x + 0.5) / 450 - 0.5, y: (y + 0.5) / 450 - 0.5 };
        if (isLogo) Object.assign(point, { k: random(), a: random() * Math.PI * 2 });
        points.push(point);
      }
    return points;
  }
  function stroke(d, width) {
    ink.lineWidth = width;
    ink.stroke(new Path2D(d));
  }

  // Two copies of the mark meet at the tips of their antennae.
  function handoff() {
    ink.translate(50, 50);
    ink.rotate(-Math.PI / 8);
    for (const side of [1, -1]) {
      ink.save();
      ink.scale(side * 0.6, 0.6);
      ink.translate(-88, -50);
      drawLogo();
      ink.restore();
    }
  }

  function delivery() {
    // Keep the return path unbroken so the ants form a trail at rest.
    stroke('M8 85 C46 86 39 57 23 64 C7 71 25 93 42 70', 3.3);
    ink.fill(new Path2D('M9 39 L92 10 L65 83 L48 55 L80 21 L41 50 Z'));
  }

  function terminal() {
    stroke('M10 26 L33 50 L10 74 M48 74 H87', 7.4);
    ink.translate(37, 11);
    ink.scale(0.62, 0.62);
    drawLogo();
  }

  // Assign nearby parts of each drawing to the same group of ants. Splitting both
  // sets along a common axis keeps most journeys short, even when scrolling back.
  function assign(ants, points) {
    if (ants.length === 1) {
      ants[0].positions.push(points[points.length >> 1]);
      return;
    }
    let left = 1,
      right = -1,
      top = 1,
      bottom = -1;
    for (const { x, y } of points) {
      left = Math.min(left, x);
      right = Math.max(right, x);
      top = Math.min(top, y);
      bottom = Math.max(bottom, y);
    }
    const axis = right - left > bottom - top ? 'x' : 'y';
    ants.sort((a, b) => a.positions.at(-1)[axis] - b.positions.at(-1)[axis]);
    points.sort((a, b) => a[axis] - b[axis]);
    const mid = ants.length >> 1;
    const split = Math.round((points.length * mid) / ants.length);
    assign(ants.slice(0, mid), points.slice(0, split));
    assign(ants.slice(mid), points.slice(split));
  }

  // Use the very same paths and cutouts as the header, even before images load.
  function drawLogo() {
    for (const path of document.querySelectorAll('#myrlet-mark path')) {
      ink.fill(new Path2D(path.getAttribute('d')), path.getAttribute('fill-rule') || 'nonzero');
    }
  }
  const logo = sample(drawLogo, 4, true);
  if (!logo.length) return;
  for (const point of logo) {
    const { x, y, k, a } = point;
    swarm.push({
      x,
      y,
      k,
      a,
      unit: 0.00225 + 0.00146 * k,
      positions: [{ x, y }],
      heading: a,
      stride: random(),
      speed: 0,
    });
  }
  const scenes = { gather: drawLogo, workflow: handoff, workspace: delivery, 'agent-handoff': terminal };
  for (const shape of Object.values(scenes).slice(1)) {
    const points = sample(shape, 2).map(({ x, y }) => ({ x: x * 0.9 + 0.018, y: y * 0.9 }));
    assign(swarm.slice(), points);
  }

  // Cache one stride in body coordinates. Each front/rear pair shares a stance
  // with the opposite middle leg. During stance the foot travels back by exactly
  // half a stride, then lifts and swings forward to its next contact point.
  const cycle = 16;
  function createSprites(color) {
    return Array.from({ length: cycle }, (_, frame) => {
      const tile = document.createElement('canvas');
      tile.width = tile.height = 96;
      const g = tile.getContext('2d');
      g.translate(48, 48);
      g.scale(30, 30);
      g.lineJoin = g.lineCap = 'round';
      g.fillStyle = g.strokeStyle = color;
      const phase = frame / cycle;
      const sway = Math.sin(phase * 2 * Math.PI);
      g.lineWidth = 0.105;
      g.beginPath();
      for (const side of [-1, 1]) {
        for (const leg of [-1, 0, 1]) {
          const q = (phase + (side > 0 === (leg === 0) ? 0.5 : 0)) % 1;
          const plant = q < 0.5;
          const reach = plant ? 0.4 - 0.8 * 2 * q : -0.4 * Math.cos((q - 0.5) * 2 * Math.PI);
          const lift = plant ? 0 : 0.16 * Math.sin((q - 0.5) * 2 * Math.PI);
          const foot = leg * 0.75 + reach + 0.1;
          const knee = leg * 0.42 + 0.08 + reach * 0.5;
          g.moveTo(0.1 + leg * 0.13, 0.09 * side);
          g.lineTo(knee, side * (0.52 - lift * 0.5));
          g.lineTo(foot, side * (0.77 - 0.12 * Math.abs(leg) - lift));
        }
        g.moveTo(0.84, side * 0.13);
        g.lineTo(1.12, side * (0.36 + 0.07 * sway));
        g.lineTo(1.46, side * (0.29 + 0.11 * sway));
      }
      g.stroke();
      // Abdomen, waist, thorax, head and antennae remain distinct at low density.
      for (const [x, y, rx, ry] of [
        [-0.68, 0.04 * sway, 0.55, 0.38],
        [-0.2, 0, 0.19, 0.12],
        [0.11, 0, 0.29, 0.23],
        [0.64, 0, 0.34, 0.31],
      ]) {
        g.beginPath();
        g.ellipse(x, y, rx, ry, 0, 0, Math.PI * 2);
        g.fill();
      }
      return tile;
    });
  }

  const TAU = 2 * Math.PI;
  const sceneIndex = () => Object.keys(scenes).indexOf(document.body.dataset.scene);
  let page = sceneIndex();
  if (page < 0) return;
  let request = 0,
    previous = 0,
    sprites;
  function goal(ant) {
    return ant.positions[page];
  }
  function settle(ant) {
    const target = goal(ant);
    ant.x = target.x;
    ant.y = target.y;
    ant.speed = 0;
    ant.arrived = true;
  }
  function depart(ant) {
    ant.arrived = false;
    const target = goal(ant);
    ant.journey = Math.hypot(target.x - ant.x, target.y - ant.y);
    ant.delay = random() * 0.28;
    ant.stepsUntilPause = 0.08 + random() * 0.14;
  }
  function populate() {
    for (const ant of swarm) {
      const target = goal(ant);
      const distance = 0.045 + random() * 0.23;
      const angle = ant.a + 0.8 * Math.sin(target.x * 15 + target.y * 13);
      ant.x = Math.max(-0.414, Math.min(0.46, target.x + Math.cos(angle) * distance));
      ant.y = Math.max(-0.44, Math.min(0.44, target.y + Math.sin(angle) * distance));
      ant.heading = angle + Math.PI + (random() - 0.5) * 1.4;
      ant.speed = 0;
      depart(ant);
    }
  }
  // Inspect the short corridor ahead, using a grid instead of scanning the colony.
  const buckets = new Map();
  function cell(x, y) {
    return Math.floor(x * 40) + 64 * Math.floor(y * 40);
  }
  function indexNeighbors() {
    buckets.clear();
    for (const ant of swarm) {
      const id = cell(ant.x, ant.y);
      ant.neighbor = buckets.get(id);
      buckets.set(id, ant);
    }
  }
  function steer(ant) {
    const hx = Math.cos(ant.heading),
      hy = Math.sin(ant.heading);
    const id = cell(ant.x, ant.y);
    let nearest = 3.3 * ant.unit,
      deflection = 0;
    for (let row = -64; row <= 64; row += 64)
      for (let col = -1; col <= 1; col++) {
        for (let other = buckets.get(id + row + col); other; other = other.neighbor) {
          if (other === ant) continue;
          const x = other.x - ant.x,
            y = other.y - ant.y;
          const ahead = x * hx + y * hy;
          if (ahead <= 0 || ahead >= nearest) continue;
          const lateral = (x * hy - y * hx) / (ant.unit + other.unit);
          if (Math.abs(lateral) > 0.98) continue;
          nearest = ahead;
          deflection = (lateral < -0.08 ? -1 : 1) * (1 - Math.abs(lateral)) * (1 - ahead / (3.3 * ant.unit));
        }
      }
    return deflection;
  }

  // Angles govern displacement, never the other way around. A turn in place
  // takes time, and the walk cycle advances by distance travelled, not by time.
  function walk(ant, dt) {
    if (ant.delay > 0) {
      ant.delay -= dt;
      return;
    }
    const dest = goal(ant),
      dx = dest.x - ant.x,
      dy = dest.y - ant.y;
    const remaining = Math.hypot(dx, dy);
    if (remaining < 0.00048) {
      settle(ant);
      return;
    }
    const near = clamp(remaining / 0.042);
    const gait = TAU * ant.stride;
    const bend = 0.32 * Math.sin(ant.a + gait * 0.053) + 0.14 * Math.sin(ant.k * 17 + gait * 0.127);
    const avoidance = steer(ant) * clamp((remaining - 0.012) / 0.035);
    const bearing = Math.atan2(dy, dx) + near * bend + avoidance * 1.22;
    const delta = bearing - ant.heading;
    const turn = Math.atan2(Math.sin(delta), Math.cos(delta));
    const maxTurn = (8 + ant.k * 6) * dt;
    ant.heading += Math.max(-maxTurn, Math.min(maxTurn, turn));
    const cruise = 0.071 + 0.039 * ant.k + Math.max(0, ant.journey - 0.15) * 0.39;
    const pace = cruise * (1 + 0.09 * Math.sin(gait * 2));
    const desired =
      Math.min(pace, remaining * 10) * Math.max(0, Math.cos(turn)) * (1 - 0.35 * Math.abs(avoidance));
    ant.speed += (desired - ant.speed) * (1 - Math.exp(-dt * 21));
    const step = Math.min(ant.speed * dt, remaining) * Math.max(0, Math.cos(turn));
    ant.x += Math.cos(ant.heading) * step;
    ant.y += Math.sin(ant.heading) * step;
    ant.stride += step / (1.6 * ant.unit) + Math.min(Math.abs(turn), maxTurn) * 0.42;
    ant.stepsUntilPause -= step;
    if (ant.stepsUntilPause < 0 && remaining > 0.032) {
      ant.delay = 0.055 + random() * 0.1;
      ant.stepsUntilPause = 0.08 + random() * 0.14;
      ant.speed = 0;
    }
  }
  function animate(now) {
    request = 0;
    // Bound the catch-up after a background tab resumes.
    const dt = Math.min(0.08, (now - previous) / 1000);
    previous = now;
    if (!canvas.width) return;
    const center = canvas.width * 0.5,
      scale = canvas.width / 1.4;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    const steps = Math.ceil(dt / 0.02);
    let moving = false;
    const still = reducedMotion.matches;
    if (!still) indexNeighbors();
    for (const ant of swarm) {
      if (still) settle(ant);
      if (!ant.arrived) {
        for (let i = 0; i < steps && !ant.arrived; i++) walk(ant, dt / steps);
        moving ||= !ant.arrived;
      }
      const size = scale * ant.unit * 3.2;
      const cs = Math.cos(ant.heading) * size,
        sn = Math.sin(ant.heading) * size;
      ctx.setTransform(cs, sn, -sn, cs, center + scale * ant.x, center + scale * ant.y);
      ctx.drawImage(sprites[Math.floor(ant.stride * cycle) % cycle], -0.5, -0.5, 1, 1);
    }
    ctx.resetTransform();
    if (moving) queue();
  }
  function queue() {
    if (!request) request = requestAnimationFrame(animate);
  }
  // Recolouring the stride frames preserves every ant’s position and gait.
  function refresh() {
    const next = sceneIndex();
    if (next < 0) return;
    if (next !== page) {
      page = next;
      swarm.forEach(depart);
    }
    sprites = createSprites(getComputedStyle(stage).getPropertyValue('--art').trim());
    queue();
  }
  function resize() {
    const side = Math.min(3072, Math.round(canvas.clientWidth * Math.min(2, window.devicePixelRatio)));
    if (side === canvas.width && side === canvas.height) return;
    canvas.width = canvas.height = side;
    queue();
  }
  function restart() {
    if (!reducedMotion.matches) populate();
    queue();
  }
  const changes = new MutationObserver(refresh);
  changes.observe(document.body, { attributeFilter: ['data-scene'] });
  changes.observe(document.documentElement, { attributeFilter: ['data-theme'] });
  new ResizeObserver(resize).observe(stage);
  reducedMotion.addEventListener('change', queue);
  replay.addEventListener('click', restart);
  refresh();
  resize();
  restart();
  replay.hidden = false;
  stage.classList.add('ready');
})();
