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

  // On small screens the two halves stay together. The wider layout places
  // one on either side of the question, preserving their shared tilt.
  const tilt = -Math.PI / 8;
  const markScale = 0.6;
  const separation = 38;
  function handoff() {
    ink.translate(50, 50);
    ink.rotate(tilt);
    for (const side of [1, -1]) {
      ink.save();
      ink.scale(side * markScale, markScale);
      ink.translate(-50 - separation, -50);
      drawLogo();
      ink.restore();
    }
  }

  // A leafcutter carrying a leaf. Keep the veins and the joints open so they
  // still read when the whole colony fits above the text on a phone.
  function leafcutter() {
    ink.fill(new Path2D(`M69 49 C41 52 22 39 14 7 C44 6 69 14 69 49 Z
      M66 47 Q47 26 21 12 Q40 31 66 47 Z
      M51 32 L46 16 L46 28 Z M40 30 L25 28 L36 25 Z`), 'evenodd');
    stroke('M65 45 L80 60 M74 55 Q76 42 84 37 M79 57 Q86 49 94 50', 2.6);
    stroke('M13 92 L21 81 L40 72 L30 84 L29 95 M43 73 L43 83 L41 94 M48 73 L54 83 L56 95 M51 73 L65 81 L71 94 M54 72 L77 77 L88 91 M53 72 L68 64', 3.8);
    for (const [x, y, rx, ry, angle] of [[22, 65, 15, 11, .36], [45, 73, 11, 7, -.18], [72, 63, 11, 10, -.4]]) {
      ink.beginPath();
      ink.ellipse(x, y, rx, ry, angle, 0, Math.PI * 2);
      ink.fill();
    }
    ink.globalCompositeOperation = 'destination-out';
    stroke('M74 60 L75 60', 4);
  }

  function machines() {
    // The same task travels between two screens with different access.
    stroke('M10 50 V24 Q10 20 14 20 H47 Q51 20 51 24 V50 M5 51 H56 L52 55 H9 Z', 3.6);
    stroke('M22 30 L28 36 L22 42 M34 42 H40', 3.3);
    stroke('M65 36 H84 V49 M78 43 L84 49 L90 43', 3.5);
    stroke('M48 65 H92 V87 H48 Z M70 88 V94 M61 95 H79', 3.8);
    stroke('M35 76 H16 V64 M10 70 L16 64 L22 70', 3.5);
    stroke('M61 76 L67 81 L78 71', 3.2);
  }

  function night() {
    ink.fill(new Path2D('M55 8 C27 5 7 26 7 50 A43 43 0 0 0 90 66 C50 79 30 36 55 8 Z'));
    for (const [x, y, r] of [[76, 23, 14], [61, 44, 8], [87, 49, 5]]) {
      ink.save();
      ink.translate(x, y);
      ink.scale(r, r);
      ink.fill(new Path2D('M0 -1 Q.14 -.14 1 0 Q.14 .14 0 1 Q-.14 .14 -1 0 Q-.14 -.14 0 -1'));
      ink.restore();
    }
  }

  function delivery() {
    // The same mark peeks out between the open flaps of the parcel.
    stroke('M17 47 L50 60 L83 47 M17 63 V77 L50 91 L83 77 V63 M50 60 V91', 4);
    stroke('M17 47 L6 58 L39 71 L50 60 L61 71 L94 58 L83 47', 4);
    ink.translate(24, 2);
    ink.scale(0.54, 0.54);
    drawLogo();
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
  const sections = [...document.querySelectorAll('main section')];
  const shapes = {
    gather: drawLogo,
    native: leafcutter,
    machines,
    workflow: handoff,
    workspace: delivery,
    away: night,
    'agent-handoff': terminal,
  };
  const scenes = sections.map(section => shapes[section.id]);
  for (const shape of scenes.slice(1)) {
    const points = sample(shape, 2).map(({ x, y }) => {
      const point = { x: x * 0.9 + 0.018, y: y * 0.9 };
      if (shape === handoff) {
        // Retain local coordinates for each half of the tilted drawing so the
        // two marks can move apart without resampling or changing the colony.
        const direction = x * Math.cos(tilt) + y * Math.sin(tilt) < 0 ? -1 : 1;
        const offset = direction * separation * markScale / 100;
        point.speaker = direction < 0 ? 0 : 1;
        point.localX = (x - offset * Math.cos(tilt)) / markScale;
        point.localY = (y - offset * Math.sin(tilt)) / markScale;
      }
      return point;
    });
    assign(swarm.slice(), points);
  }

  // Nearby matching leaves a straight seam when the two speakers arrive
  // at different times. Exchange alternate neighbours of similar height so
  // each group contributes throughout the drawing, in either direction.
  const pairedPose = scenes.indexOf(handoff);
  const groups = [[], []];
  for (const { positions } of swarm) groups[positions[pairedPose].speaker].push(positions);
  for (const group of groups) group.sort((a, b) => a[pairedPose].localY - b[pairedPose].localY);
  const [left, right] = groups;
  for (let i = 0; i < Math.min(left.length, right.length); i += 2) {
    [left[i][pairedPose], right[i][pairedPose]] = [right[i][pairedPose], left[i][pairedPose]];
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
  const sceneIndex = () => sections.findIndex(section => section.id === document.body.dataset.scene);
  let page = sceneIndex();
  if (page < 0) return;
  let request = 0,
    previous = 0,
    sprites;
  const speakers = [...document.querySelectorAll('.speaker')];
  const cursor = document.querySelector('.cursor');
  let spread = false, scale = 1, ratio = 1, shift = 0;

  // Positions use the hero mark as their unit of length. Keep the walking
  // surface fixed, but let the destinations follow their text in the document.
  function destination(element, width) {
    const rect = element.getBoundingClientRect();
    const top = sections[page].getBoundingClientRect().top;
    const surface = canvas.getBoundingClientRect();
    return {
      x: (rect.left + rect.width / 2 - surface.left - surface.width / 2) / scale,
      y: (rect.top + rect.height / 2 - top - canvas.clientHeight / 2) / scale,
      size: width / scale,
    };
  }
  function place() {
    const id = sections[page].id;
    let frame = { x: 0, y: 0, size: 1 };
    let pair;
    if (spread) {
      if (id === 'gather') frame.x = canvas.clientWidth * .198 / scale;
      if (id === 'native') frame = { x: -canvas.clientWidth * .222 / scale, y: 0, size: .85 };
      if (id === 'machines' || id === 'away') frame = { x: canvas.clientWidth * .222 / scale, y: 0, size: .88 };
      if (id === 'workflow') {
        pair = speakers.map(el => destination(el, Math.min(el.offsetWidth, el.offsetHeight) * 1.03));
      }
      if (id === 'workspace') frame = { x: -canvas.clientWidth * .245 / scale, y: 0, size: .9 };
      if (id === 'agent-handoff') frame = destination(cursor, cursor.offsetWidth * 1.08);
    }
    for (const ant of swarm) {
      const point = ant.positions[page];
      const { x, y, size } = pair ? pair[point.speaker] : frame;
      ant.target = {
        x: x + size * (pair ? point.localX : point.x),
        y: y + size * (pair ? point.localY : point.y),
      };
      ant.targetSize = pair ? size / (markScale * 0.9) : size;
    }
  }
  // Keep the terminal between the words at every scroll position.
  function scrollOffset() {
    if (!spread) return 0;
    const section = sections[page];
    const top = section.getBoundingClientRect().top;
    if (section.id === 'agent-handoff') return top / scale;
    // Let the larger illustrations linger at the fold as the copy scrolls out.
    const limit = canvas.clientHeight * .16;
    return Math.max(-limit, Math.min(limit, top)) / scale;
  }
  function settle(ant) {
    const target = ant.target;
    ant.x = target.x;
    ant.y = target.y;
    ant.size = ant.targetSize;
    ant.speed = 0;
    ant.arrived = true;
  }
  function pauseInterval(ant) {
    // Space out the pauses on the longer routes across the screen.
    return (0.08 + random() * 0.14) * Math.max(1, ant.journey / 0.55);
  }
  function depart(ant, balance = false) {
    ant.arrived = false;
    const target = ant.target;
    ant.journey = Math.hypot(target.x - ant.x, target.y - ant.y);
    // Aim for a loose arrival window in simulation seconds. Start long trips
    // at a higher pace to leave room for extra pauses and braking.
    ant.timeLeft = balance ? 3.9 - 0.9 * ant.k - 0.9 * clamp(ant.journey) : 0;
    ant.delay = random() * 0.28;
    ant.stepsUntilPause = pauseInterval(ant);
  }
  function populate() {
    const left = spread ? canvas.clientWidth * 0.198 / scale : 0;
    for (const ant of swarm) {
      const target = ant.target;
      const distance = (0.045 + random() * 0.23) * ant.size;
      const angle = ant.a + 0.8 * Math.sin(target.x * 15 + target.y * 13);
      ant.x = target.x + Math.cos(angle) * distance;
      ant.y = target.y + Math.sin(angle) * distance;
      if (!spread || page === 0) {
        ant.x = Math.max(left - .414, Math.min(left + .46, ant.x));
        ant.y = Math.max(-.44, Math.min(.44, ant.y));
      }
      ant.heading = angle + Math.PI + (random() - 0.5) * 1.4;
      ant.speed = 0;
      depart(ant);
    }
  }
  // Inspect the short corridor ahead, using a grid instead of scanning the colony.
  const buckets = new Map();
  const rowWidth = 256;
  function cell(x, y) {
    return Math.floor(x * 40) + rowWidth * Math.floor(y * 40);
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
    for (let row = -rowWidth; row <= rowWidth; row += rowWidth)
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
    if (ant.timeLeft) ant.timeLeft = Math.max(0.12, ant.timeLeft - dt);
    if (ant.delay > 0) {
      ant.delay -= dt;
      return;
    }
    const dest = ant.target,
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
    // Face the destination before steering around neighbours. Otherwise two
    // ants departing in opposite directions can keep each other turning in place.
    const avoidance = steer(ant) * clamp(ant.speed / 0.05) * clamp((remaining - 0.012) / 0.035);
    const bearing = Math.atan2(dy, dx) + near * bend + avoidance * 1.22;
    const delta = bearing - ant.heading;
    const turn = Math.atan2(Math.sin(delta), Math.cos(delta));
    const maxTurn = (8 + ant.k * 6) * dt;
    ant.heading += Math.max(-maxTurn, Math.min(maxTurn, turn));
    const cruise = 0.071 + 0.039 * ant.k + Math.max(0, ant.journey - 0.15) * 0.39;
    // Recalculate after each detour, but cap catch-up speed and keep even
    // a short trip back after a reversal moving at a walking pace.
    const speed = ant.timeLeft ? Math.max(0.018, Math.min(cruise * 1.7, remaining / ant.timeLeft)) : cruise;
    const pace = speed * (1 + 0.09 * Math.sin(gait * 2));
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
      ant.stepsUntilPause = pauseInterval(ant);
      ant.speed = 0;
    }
  }
  // Carry the gesture's pace into the formation and taper back to 1×.
  let lastTurn = 0, boost = 0;
  function momentum(now) {
    return boost * Math.exp(-Math.max(0, now - lastTurn) / 1050);
  }
  function animate(now) {
    request = 0;
    // Bound the catch-up after a background tab resumes.
    const dt = Math.min(0.12, Math.max(0, now - previous) / 1000 * (1 + momentum(now)));
    previous = now;
    if (!canvas.width) return;
    const centerX = canvas.width / 2;
    const pixels = scale * ratio;
    // Preserve distinct silhouettes even when a single ant is only a pixel wide.
    const density = spread ? 1 : 1 + .48 * clamp((520 - scale) / 320);
    const previousShift = shift;
    shift = scrollOffset();
    const centerY = canvas.height / 2 + shift * pixels;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    const steps = Math.ceil(dt / 0.02);
    let moving = false;
    const still = reducedMotion.matches;
    const sizeStep = 1 - Math.exp(-dt * 3);
    if (!still && swarm.some(ant => !ant.arrived)) {
      if (shift !== previousShift) {
        for (const ant of swarm) if (!ant.arrived) ant.y += previousShift - shift;
      }
      indexNeighbors();
    }
    for (const ant of swarm) {
      if (still) settle(ant);
      if (!ant.arrived) {
        ant.size += (ant.targetSize - ant.size) * sizeStep;
        for (let i = 0; i < steps && !ant.arrived; i++) walk(ant, dt / steps);
        moving ||= !ant.arrived;
      }
      const size = pixels * ant.unit * ant.size * 3.2 * density;
      const cs = Math.cos(ant.heading) * size,
        sn = Math.sin(ant.heading) * size;
      ctx.setTransform(cs, sn, -sn, cs, centerX + pixels * ant.x, centerY + pixels * ant.y);
      ctx.drawImage(sprites[Math.floor(ant.stride * cycle) % cycle], -0.5, -0.5, 1, 1);
    }
    ctx.resetTransform();
    if (moving) queue();
  }
  function queue() {
    if (!request) request = requestAnimationFrame(animate);
  }
  // Recolouring the stride frames preserves every ant’s position and gait.
  function refresh(instant = false) {
    const next = sceneIndex();
    if (next < 0) return;
    if (next !== page) {
      const balance = spread && (page === pairedPose || next === pairedPose);
      page = next;
      place();
      const previousShift = shift;
      shift = scrollOffset();
      for (const ant of swarm) {
        ant.y += previousShift - shift;
        if (instant) settle(ant);
        else depart(ant, balance);
      }
    }
    sprites = createSprites(getComputedStyle(stage).getPropertyValue('--art').trim());
    queue();
  }
  function resize() {
    const width = canvas.clientWidth, height = canvas.clientHeight;
    if (!width || !height) {
      canvas.width = canvas.height = 0;
      return;
    }
    spread = getComputedStyle(stage).getPropertyValue('--spread') === '1';
    ratio = Math.min(2, window.devicePixelRatio, 3200 / Math.max(width, height));
    scale = spread ? Math.min(width * .615, height * .97) : width / 1.4;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    place();
    shift = scrollOffset();
    swarm.forEach(settle);
    queue();
  }
  function restart() {
    boost = 0;
    previous = performance.now();
    if (canvas.width && !reducedMotion.matches) populate();
    queue();
  }
  const changes = new MutationObserver(() => refresh());
  const deck = document.querySelector('main');
  deck.addEventListener('chapterchange', event => {
    lastTurn = performance.now();
    boost = event.detail.pace;
    refresh(!boost);
  });
  changes.observe(document.documentElement, { attributeFilter: ['data-theme'] });
  const observer = new ResizeObserver(() => {
    if (canvas.width !== Math.round(canvas.clientWidth * ratio) ||
        canvas.height !== Math.round(canvas.clientHeight * ratio)) {
      resize();
    } else if (spread) {
      place();
      swarm.forEach(ant => { if (ant.arrived) settle(ant); });
      queue();
    }
  });
  observer.observe(stage);
  document.querySelectorAll('.meeting, .story, .prompt, .cursor').forEach(el => observer.observe(el));
  deck.addEventListener('scroll', () => { if (spread) queue(); }, { passive: true });
  reducedMotion.addEventListener('change', queue);
  replay.addEventListener('click', restart);
  stage.classList.add('ready');
  refresh();
  resize();
  restart();
  replay.hidden = false;
})();
