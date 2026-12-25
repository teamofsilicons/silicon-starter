const WIDTH = 13, HEIGHT = 11;

/** A small pixel creature on a soft gradient, drawn from an id: the same id always gets the same one. */
export function PixelMark({ id, bare = false }: { id: string; bare?: boolean }) {
  let seed = 2166136261;
  for (const letter of id) seed = Math.imul(seed ^ letter.charCodeAt(0), 16777619);
  const random = () => { seed ^= seed << 13; seed ^= seed >>> 17; seed ^= seed << 5; return (seed >>> 0) / 2 ** 32; };
  for (let i = 0; i < 4; i++) random();
  const hue = Math.floor(random() * 360), turn = 50 + Math.floor(random() * 90), tall = .8 + random() * .35;
  const shades = new Map<string, string>();
  for (let y = 0; y < HEIGHT; y++) for (let x = 0; x <= WIDTH >> 1; x++) {
    const distance = Math.hypot((x - 6) / 6, (y - 5) / 5 * tall) + (random() - .5) * .34;
    if (distance > 1) continue;
    for (const column of new Set([x, WIDTH - 1 - x])) {
      const band = Math.floor((column + y) / (WIDTH + HEIGHT) * 6);
      const light = distance > .82 ? 84 : 56 + Math.floor(random() * 3) * 6;
      const fill = `hsl(${(hue + turn * band / 5) % 360 | 0} 84% ${light}%)`;
      shades.set(fill, `${shades.get(fill) || ''}M${column} ${y}h1v1h-1z`);
    }
  }
  const creature = <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} shapeRendering="crispEdges" aria-hidden="true">
    {[...shades].map(([fill, d]) => <path key={fill} fill={fill} d={d} />)}
    <path fill="#111" d="M4 4h1v1h-1zM8 4h1v1h-1z" /><path fill="#fff" d="M5 4h1v1h-1zM9 4h1v1h-1z" />
  </svg>;
  return bare ? creature : <div className="art" style={{ '--from': hue, '--to': hue + turn } as React.CSSProperties}>{creature}</div>;
}
