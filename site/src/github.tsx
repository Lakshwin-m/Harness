import { useEffect, useState } from "react";
import { Icon } from "./icons";
import { palette } from "./pixel";

export const repo = "lakshwin/Harness";
const cacheKey = "github-stars";
const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });

// The live star count, asked for once per visit. Null until known, or when GitHub can't be reached.
function useStars() {
  const [stars, setStars] = useState(() => {
    if (typeof sessionStorage === "undefined") return null;
    try { return Number(sessionStorage.getItem(cacheKey)) || null; } catch { return null; }
  });
  useEffect(() => {
    if (stars !== null) return;
    const request = new AbortController();
    fetch(`https://api.github.com/repos/${repo}`, { signal: request.signal })
      .then(response => response.ok ? response.json() : Promise.reject(response.status))
      .then(({ stargazers_count: count }) => {
        setStars(count);
        try { sessionStorage.setItem(cacheKey, count); } catch {}
      })
      .catch(() => {});
    return () => request.abort();
  }, []);
  return stars;
}

export function StarButton() {
  const stars = useStars();
  return <a className="star-button" href={`https://github.com/${repo}`} target="_blank" rel="noreferrer"
    aria-label={stars === null ? "Star Harness on GitHub" : `Star Harness on GitHub, ${stars} stars`}>
    <Icon name="github"/><Icon name="star"/><span>{stars === null ? "Star" : compact.format(stars)}</span></a>;
}

// A pixel arrow climbing to the star button in the header.
const arrow = [
  "...........#....",
  "..........###...",
  ".........#####..",
  "........#..#..#.",
  "...........#....",
  "...........#....",
  "..........##....",
  ".........##.....",
  ".......###......",
  "########........",
];

export function StarNote() {
  const path = arrow.flatMap((row, y) => [...row].flatMap((c, x) => c === "#" ? [`M${x} ${y}h1v1h-1z`] : [])).join("");
  return <a className="star-note" href={`https://github.com/${repo}`} target="_blank" rel="noreferrer">
    <span>Star on GitHub</span>
    <svg viewBox={`0 0 ${arrow[0].length} ${arrow.length}`} aria-hidden="true" shapeRendering="crispEdges"><path d={path}/></svg>
  </a>;
}
