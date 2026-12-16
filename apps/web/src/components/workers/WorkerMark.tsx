import { Aperture, Box, Command, Diamond, Flower, Hexagon, Layers, Orbit, Sparkle, Triangle, Waves, Waypoints } from "lucide-react";

// The mark belongs to the enrolled worker. Presence, name, roles and the
// current sort order can all change without changing this visual identity.
const marks = [Aperture, Box, Command, Diamond, Flower, Hexagon, Layers, Orbit, Sparkle, Triangle, Waves, Waypoints];

export function WorkerMark({ id }: { id: string }) {
  let hash = 2166136261;
  for (let i = 0; i < id.length; i++) hash = Math.imul(hash ^ id.charCodeAt(i), 16777619);
  const shape = (hash >>> 0) % marks.length;
  const Glyph = marks[shape];
  return (
    <span className="worker-mark" data-shape={shape} data-ink={(hash >>> 12) % 6} aria-hidden="true">
      <Glyph strokeWidth={2.2} />
    </span>
  );
}
