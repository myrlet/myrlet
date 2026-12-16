/** The landing page's walking ant (site/assets/swarm.js), simplified for a
 * small SVG. Opposite middle legs move with each front/rear pair. */
export function TrailAnt() {
  return (
    <svg className="trail-ant" viewBox="-15 -10 32 20" width="21" height="14"
      aria-hidden="true" focusable="false" fill="currentColor">
      <g fill="none" stroke="currentColor" strokeWidth="1.35" strokeLinecap="round" strokeLinejoin="round">
        <path className="ant-tripod" d="M-1 -1 -4 -5 -8 -7 M2 -1 5 -5 10 -7 M1 1 1 5 -1 8" />
        <path className="ant-tripod" d="M-1 1 -4 5 -8 7 M2 1 5 5 10 7 M1 -1 1 -5 -1 -8" />
        <path d="M8 -1 11 -4 15 -3 M8 1 11 4 15 3" />
      </g>
      <ellipse cx="-7" cy="0" rx="5.5" ry="4" />
      <ellipse cx="-2" cy="0" rx="2" ry="1.25" />
      <ellipse cx="1.1" cy="0" rx="2.9" ry="2.45" />
      <ellipse cx="6.6" cy="0" rx="3.5" ry="3.2" />
    </svg>
  );
}

/** A small search illustration. The ants follow the rim and settle, leaving
 * a static magnifier for the rest of the empty state. */
export function SearchTrail() {
  return (
    <svg className="search-trail" viewBox="-42 -42 106 106" width="100" height="100" aria-hidden="true" focusable="false">
      {Array.from({ length: 15 }, (_, i) => (
        <g key={i} transform={`rotate(${24 * i}) translate(33 0) rotate(90)`}>
          <g className="search-walker"><g transform="scale(.56) translate(-10.5 -7)"><TrailAnt /></g></g>
        </g>
      ))}
      <g transform="rotate(45)">
        {[44, 58, 72].map(x => (
          <g key={x} transform={`translate(${x} 0)`}>
            <g className="search-walker"><g transform="scale(.64) translate(-10.5 -7)"><TrailAnt /></g></g>
          </g>
        ))}
      </g>
    </svg>
  );
}
