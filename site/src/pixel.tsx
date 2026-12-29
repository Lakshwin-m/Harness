// Pixel art shared with the terminal UI: same palette and wordmark as src/ui.

export const palette = {
  navy: "#171226", yellow: "#fbbf24", red: "#f97316",
  blue: "#06b6d4", pink: "#f43f5e", cream: "#f8fafc"
};

// HARNESS, one block between letters (copied from src/ui/logo.cpp).
const mark = [
  "#...#..###..####..#...#..#####..####..####",
  "#...#.#...#.#...#.#...#..#.....#.....#....",
  "#...#.#...#.#...#.#...#..#.....#.....#....",
  "#####.#####.####..#.#.#..#####..###...###.",
  "#...#.#...#.#.#...#.#.#..#.....#.....#....",
  "#...#.#...#.#..#..##.##..#.....#.....#....",
  "#...#.#...#.#...#.#...#..#####.####..####",
];

function cells(draw) {
  return mark.flatMap((row, y) => [...row].flatMap((c, x) => c === "#" ? [draw(x, y)] : []));
}

export function PixelMark({ color = palette.cream, className = "", label = "Harness" }) {
  return <svg className={`pixel-mark ${className}`} viewBox={`0 0 ${mark[0].length} ${mark.length}`} role="img" aria-label={label} shapeRendering="crispEdges">
    <path fill={color} d={cells((x, y) => `M${x} ${y}h1v1h-1z`).join("")}/>
  </svg>;
}

// Logo: a lightning bolt in four bands of the splash colours, 6 by 8 blocks.
// public/logo.svg is the same drawing, centred on a square for the favicon.
const bolt = [
  [palette.yellow, "M3 0h3v1h-1v1h-3v-1h1z"],
  [palette.red, "M1 2h3v1h2v1h-6v-1h1z"],
  [palette.blue, "M2 4h3v1h-1v1h-3v-1h1z"],
  [palette.pink, "M1 6h2v1h-1v1h-1z"],
];

export function LogoBolt() {
  return <svg className="bolt" viewBox="0 0 6 8" aria-hidden="true" shapeRendering="crispEdges">
    {bolt.map(([fill, d]) => <path key={fill} fill={fill} d={d}/>)}
  </svg>;
}
