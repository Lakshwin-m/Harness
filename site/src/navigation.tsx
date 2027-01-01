import { useEffect, useRef, useState } from "react";
import { pages } from "../pages.js";
import { StarButton, repo } from "./github";
import { Icon } from "./icons";
import { sectionId } from "./content";
import { LogoBolt, PixelMark, palette } from "./pixel";

const groups = [...new Set(pages.map(p => p[0]))];
const shortcut = "Ctrl K";

export function Logo({ href = "#top" }) {
  return <a className="logo" href={href} aria-label="Harness home"><LogoBolt/><PixelMark className="nav-mark" color="currentColor"/></a>;
}

// base is "/docs" on the landing page and "" on the docs page.
function Links({ base = "" }) {
  return <><a href={`${base}#overview`}>Docs</a><a href={`${base}#cli`}>CLI</a><a href={`${base}#sdk`}>SDK</a></>;
}

export function SearchBox({ onSearch }) {
  return <button className="searchbox" onClick={onSearch}><Icon name="search"/><span>Search</span><kbd>{shortcut}</kbd></button>;
}

// Pages by group; the page being read lists its sections as a tree.
export function DocNav({ page, section, base = "" }) {
  return groups.map(group => <section key={group}><b>{group}</b>
    {pages.filter(p => p[0] === group).map(([, key, title, , ...sections]) => <div key={key}>
      <a aria-current={page === key ? "true" : undefined} href={`${base}#${key}`}>{title}</a>
      {page === key && <div className="tree">{sections.map(([name]) =>
        <a key={name} className={section === sectionId(key, name) ? "active" : ""} href={`${base}#${sectionId(key, name)}`}>{name}</a>)}</div>}
    </div>)}
  </section>);
}

export function Header({ onTheme, onSearch, base = "" }) {
  const [open, setOpen] = useState(false);
  const header = useRef(null);
  useEffect(() => {
    const close = e => { if (!header.current?.contains(e.target) || e.key === "Escape" || e.target.closest?.(".drawer a")) setOpen(false); };
    const media = matchMedia("(max-width: 900px)");
    const resize = () => setOpen(false);
    document.addEventListener("click", close);
    document.addEventListener("keydown", close);
    media.addEventListener("change", resize);
    return () => {
      document.removeEventListener("click", close);
      document.removeEventListener("keydown", close);
      media.removeEventListener("change", resize);
    };
  }, []);
  const search = () => { setOpen(false); onSearch(); };
  return <header ref={header}><div className="bar wrap"><Logo href={base ? "#top" : "/"}/>
    <nav className="links" aria-label="Sections"><Links base={base}/></nav>
    <StarButton/>
    <button id="search" aria-label="Search docs" onClick={search}><Icon name="search"/></button>
    <button id="theme" aria-label="Switch theme" onClick={onTheme}><Icon name="moon"/><Icon name="sun"/></button>
    <button id="menu" aria-label="Navigation" aria-expanded={open} onClick={() => setOpen(!open)}><Icon name="menu"/></button>
  </div><nav className="drawer" hidden={!open}><SearchBox onSearch={search}/><div className="drawer-links"><Links base={base}/></div><DocNav base={base}/></nav></header>;
}

export function Footer({ base = "" }) {
  return <footer><div className="wrap">
    <a className="status" href={base ? "#top" : "/"}><PixelMark color={palette.yellow}/><span>fast, minimal coding agent</span></a>
    <nav aria-label="Footer"><Links base={base}/>
      <a className="footer-gh" href={`https://github.com/${repo}`} target="_blank" rel="noreferrer"><Icon name="github"/>GitHub</a>
    </nav>
  </div></footer>;
}
