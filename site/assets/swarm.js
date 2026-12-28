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

  // Use the same geometry for the sampling mask and the static, motion-free artwork.
  const mask = document.createElement('canvas');
  mask.width = mask.height = 450;
  let ink, highlightColor;
  // The sampling mask uses alpha for occupancy and red for the part of a
  // formation that tells the story. Display colours come from the theme.
  function highlight() {
    ink.fillStyle = ink.strokeStyle = highlightColor;
  }
  // Each drawing is a destination for the same ants, never a second cloud.
  function sample(draw, stride, isLogo = false) {
    ink = mask.getContext('2d', { willReadFrequently: true });
    if (!ink) return [];
    highlightColor = 'red';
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
        point.accent = pixels[(450 * y + x) * 4] > 128;
        if (isLogo) Object.assign(point, { k: random(), a: random() * Math.PI * 2 });
        points.push(point);
      }
    return points;
  }
  function stroke(d, width) {
    ink.lineWidth = width;
    ink.stroke(new Path2D(d));
  }

  // Keep the original mark intact in every formation, including its cutout.
  function mark(x, y, size, mirror = false) {
    ink.save();
    ink.translate(x, y);
    ink.scale(mirror ? -size : size, size);
    ink.translate(-50, -50);
    drawLogo();
    ink.restore();
  }

  // The same silhouette grows in three steps.
  function growth() {
    mark(12, 86, .24);
    mark(30, 62, .36);
    highlight();
    mark(68, 30, .65);
  }

  // A primary route and one unchosen alternative share a starting point.
  function handoff() {
    mark(18, 50, .43);
    mark(83, 76, .35, true);
    ink.setLineDash([.1, 8]);
    stroke('M42 57 Q47 78 61 78', 4);
    ink.setLineDash([]);
    highlight();
    mark(83, 24, .38, true);
    stroke('M37 50 C51 50 42 24 61 24 M54 17 L61 24 L54 31', 4.2);
  }

  // The worker has left the conversation and is still moving.
  function continuity() {
    stroke('M37 26 H30 C15 26 6 36 6 53 C6 65 11 73 20 77 L16 91 L35 81 H47 C63 81 72 71 72 55', 5.3);
    highlight();
    mark(74, 24, .52);
    ink.setLineDash([.1, 10]);
    stroke('M22 56 Q43 60 54 42', 5.1);
  }

  function terminal() {
    stroke('M10 26 L33 50 L10 74 M48 74 H87', 7.4);
    mark(68, 42, .62);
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
  const sections = [...document.querySelectorAll('main section')];
  const shapes = {
    gather: drawLogo,
    native: growth,
    machines: handoff,
    away: continuity,
    'agent-handoff': terminal,
  };
  // Assign in chapter order, but only as far as the reader has travelled.
  function prepare() {
    if (!swarm.length) {
      const logo = sample(drawLogo, 4, true);
      if (!logo.length) return false;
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
    }
    for (let i = swarm[0].positions.length; i <= page; i++) {
      const points = sample(shapes[sections[i].id], 2).map(({ x, y, accent }) => ({
        x: x * .9,
        y: y * .9,
        accent,
      }));
      if (!points.length) return false;
      assign(swarm.slice(), points);
    }
    return true;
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
    sprites,
    accentSprites;
  const routes = document.querySelector('.routes');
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
  function frameForChapter() {
    const id = sections[page].id;
    let frame = { x: 0, y: 0, size: 1 };
    if (spread) {
      if (id === 'gather') frame.x = canvas.clientWidth * .198 / scale;
      if (id === 'native') frame = { x: -canvas.clientWidth * .222 / scale, y: 0, size: .85 };
      if (id === 'away') frame = { x: canvas.clientWidth * .222 / scale, y: 0, size: .88 };
      if (id === 'machines') frame = destination(routes, routes.offsetHeight * 1.36);
      if (id === 'agent-handoff') frame = destination(cursor, cursor.offsetWidth * 1.08);
    }
    return frame;
  }
  function place(frame) {
    for (const ant of swarm) {
      const point = ant.positions[page];
      ant.target = { x: frame.x + frame.size * point.x, y: frame.y + frame.size * point.y };
      ant.targetSize = spread && sections[page].id === 'machines' ? frame.size * 1.18 : frame.size;
    }
  }
  // Keep the route diagram and terminal aligned with their headings on scroll.
  function scrollOffset() {
    if (!spread) return 0;
    const section = sections[page];
    const top = section.getBoundingClientRect().top;
    if (section.id === 'agent-handoff' || section.id === 'machines') return top / scale;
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
  function populate(scatter) {
    const left = spread ? canvas.clientWidth * 0.198 / scale : 0;
    for (const ant of swarm) {
      const target = ant.target;
      const distance = (0.045 + random() * 0.23) * ant.size * scatter;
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
  // As the ants settle, trace the chosen path from left to right once.
  // Direct keyboard navigation and reduced motion show the final ink at once.
  let reveal = 1;
  function momentum(now) {
    return boost * Math.exp(-Math.max(0, now - lastTurn) / 1050);
  }
  function drawStill(frame, color, accent) {
    const pixels = scale * ratio;
    const size = frame.size * pixels * (page === 0 ? 1 : .9);
    ink = ctx;
    highlightColor = accent;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.save();
    ctx.translate(canvas.width / 2 + frame.x * pixels, canvas.height / 2 + (frame.y + shift) * pixels);
    ctx.scale(size / 100, size / 100);
    ctx.translate(-50, -50);
    ctx.lineCap = ctx.lineJoin = 'round';
    ctx.fillStyle = ctx.strokeStyle = color;
    shapes[sections[page].id]();
    ctx.restore();
  }

  function paint(dt, previousShift) {
    const centerX = canvas.width / 2;
    const pixels = scale * ratio;
    // Preserve distinct silhouettes even when a single ant is only a pixel wide.
    const density = spread ? 1 : 1 + .48 * clamp((520 - scale) / 320);
    const centerY = canvas.height / 2 + shift * pixels;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    const steps = Math.ceil(dt / 0.02);
    let moving = 0;
    const sizeStep = 1 - Math.exp(-dt * 3);
    if (swarm.some(ant => !ant.arrived)) {
      if (shift !== previousShift) {
        for (const ant of swarm) if (!ant.arrived) ant.y += previousShift - shift;
      }
      indexNeighbors();
    }
    for (const ant of swarm) {
      if (!ant.arrived) {
        ant.size += (ant.targetSize - ant.size) * sizeStep;
        for (let i = 0; i < steps && !ant.arrived; i++) walk(ant, dt / steps);
        if (!ant.arrived) moving++;
      }
      const size = pixels * ant.unit * ant.size * 3.2 * density;
      const cs = Math.cos(ant.heading) * size,
        sn = Math.sin(ant.heading) * size;
      ctx.setTransform(cs, sn, -sn, cs, centerX + pixels * ant.x, centerY + pixels * ant.y);
      const point = ant.positions[page];
      const frames = point.accent && reveal >= point.x + .5 ? accentSprites : sprites;
      ctx.drawImage(frames[Math.floor(ant.stride * cycle) % cycle], -0.5, -0.5, 1, 1);
    }
    ctx.resetTransform();
    // Wait for the shapes to be legible before illuminating the route.
    if (reveal < 1 && moving < swarm.length * .2) {
      reveal = clamp(reveal + dt / .68);
      queue(); // Draw the last step even if every ant has stopped walking.
    } else if (moving) queue();
  }
  let visible = false, dirty = true, scatter = .24, still = false;
  let color, accent, scrolled = false;
  function queue() {
    if (visible && !document.hidden && !request) request = requestAnimationFrame(animate);
  }
  function pause() {
    cancelAnimationFrame(request);
    request = previous = 0;
  }
  function invalidate() {
    dirty = true;
    queue();
  }
  function resize(style) {
    const width = canvas.clientWidth, height = canvas.clientHeight;
    const wide = style.getPropertyValue('--spread') === '1';
    const dpr = Math.min(2, window.devicePixelRatio, 3200 / Math.max(width, height));
    const resized = (!sprites && !still) || spread !== wide || ratio !== dpr || canvas.width !== Math.round(width * dpr) ||
      canvas.height !== Math.round(height * dpr);
    if (resized) {
      spread = wide;
      ratio = dpr;
      scale = spread ? Math.min(width * .615, height * .97) : width / 1.4;
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
    }
    return resized;
  }
  function refresh(now, previousShift) {
    if (!canvas.clientWidth || !canvas.clientHeight) return;
    dirty = false;
    const style = getComputedStyle(stage);
    const resized = resize(style);
    const from = page;
    page = sceneIndex();
    const frame = frameForChapter();
    shift = scrollOffset();
    const art = style.getPropertyValue('--art').trim();
    const highlight = style.getPropertyValue('--highlight').trim();
    if (reducedMotion.matches) {
      still = true;
      scatter = 0;
      drawStill(frame, art, highlight);
      return;
    }
    const accented = sections[page].classList.contains('principle');
    if (!prepare()) {
      stage.classList.remove('ready');
      replay.hidden = true;
      return;
    }
    place(frame);
    const instant = resized || still || !sprites || (from !== page && !boost);
    const balance = spread && (sections[from].id === 'machines' || sections[page].id === 'machines');
    for (const ant of swarm) {
      if (instant || (from === page && ant.arrived)) settle(ant);
      else if (from !== page) {
        ant.y += previousShift - shift;
        depart(ant, balance);
      }
    }
    if (from !== page || instant || scatter) {
      reveal = accented && (scatter || !instant) ? 0 : 1;
      previousShift = shift;
      previous = now;
    }
    still = false;
    if (color !== art) sprites = createSprites(art);
    if (accented && accent !== highlight) accentSprites = createSprites(highlight);
    color = art;
    if (accented) accent = highlight;
    if (scatter) populate(scatter);
    scatter = 0;
    return previousShift;
  }
  function animate(now) {
    request = 0;
    if (document.hidden || !visible) return;
    // Smaller marks and zoomed-out pages don't need full-rate paint. Never
    // throttle a layout, preference or chapter change behind a walking frame.
    if (!dirty && (ratio < 1 || scale < 420) && now - previous < 32) return queue();
    let previousShift = shift;
    if (dirty) {
      previousShift = refresh(now, shift);
      if (previousShift === undefined) return;
    } else if (scrolled) {
      shift = scrollOffset();
    }
    scrolled = false;
    const dt = previous ? Math.min(.12, (now - previous) / 1000 * (1 + momentum(now))) : 0;
    previous = now;
    paint(dt, previousShift);
  }

  const deck = document.querySelector('main');
  const changes = new MutationObserver(([change]) => {
    if (change.oldValue !== document.documentElement.dataset.theme) invalidate();
  });
  const sizes = new ResizeObserver(invalidate);
  const view = new IntersectionObserver(entries => {
    visible = entries.at(-1).isIntersecting;
    if (visible) invalidate();
    else pause();
  });
  function attach() {
    const listeners = new AbortController();
    const { signal } = listeners;
    view.observe(stage);
    sizes.observe(stage);
    document.querySelectorAll('.routes, .prompt, .cursor').forEach(el => sizes.observe(el));
    changes.observe(document.documentElement, { attributeFilter: ['data-theme'], attributeOldValue: true });
    window.addEventListener('resize', invalidate, { signal });
    document.addEventListener('visibilitychange', () => document.hidden ? pause() : invalidate(), { signal });
    deck.addEventListener('chapterchange', event => {
      lastTurn = performance.now();
      boost = event.detail.pace;
      scatter = 0;
      invalidate();
      // main.js animates the same deck for chapter entry. Re-read its stable
      // geometry once that transform has settled so scrollOffset cannot retain
      // the temporary ±28px transition offset.
      if (event.detail.pace) setTimeout(invalidate, 300);
    }, { signal });
    deck.addEventListener('scroll', () => {
      if (!spread) return;
      scrolled = true;
      if (still) invalidate();
      else queue();
    }, { passive: true, signal });
    reducedMotion.addEventListener('change', invalidate, { signal });
    replay.addEventListener('click', () => {
      boost = 0;
      scatter = 1;
      invalidate();
    }, { signal });
    window.addEventListener('pagehide', () => {
      visible = false;
      pause();
      listeners.abort();
      view.disconnect();
      sizes.disconnect();
      changes.disconnect();
    }, { once: true });
  }
  stage.classList.add('ready');
  replay.hidden = false;
  attach();
  window.addEventListener('pageshow', event => { if (event.persisted) attach(); });
})();
