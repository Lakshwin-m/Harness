import { Fragment } from "react";
import { CopyButton } from "./copy";

export const slug = s => s.toLowerCase().replace(/[^a-z0-9]+/g, "-");
// Every page is a section of one document, so heading IDs are scoped by page.
export const sectionId = (page, name) => `${page}-${slug(name)}`;

export function Inline({ text }) {
  return text.split(/(`[^`]+`|\[[^\]]+\]\([^)]+\))/g).map((part, i) => {
    if (part.startsWith("`") && part.endsWith("`")) return <code key={i}>{part.slice(1,-1)}</code>;
    const link = part.match(/^\[([^\]]+)\]\(([^)]+)\)$/);
    if (!link) return <Fragment key={i}>{part}</Fragment>;
    const external = link[2].startsWith("http");
    const props = external ? { href: link[2], target: "_blank", rel: "noreferrer" }
      : { href: /^(?:#|\/)/.test(link[2]) ? link[2] : "#" + link[2] };
    return <a key={i} {...props}>{link[1]}</a>;
  });
}

function Highlight({ source }) {
  return source.split(/("[^"\n]*"|\b(?:import|from|await|new|const|try|finally|return|if|export|harness|cargo|npm|node)\b)/g)
    .map((part,i) => i%2 ? <span key={i} className={part.startsWith('"') ? "str" : "key"}>{part}</span> : part);
}

function Listing({ lang, source }) {
  return <div className="listing"><div>{lang}<CopyButton source={source} label="Copy code"/></div><pre><code><Highlight source={source}/></code></pre></div>;
}

export function Block({ block }) {
  if (typeof block === "string") return <p><Inline text={block}/></p>;
  const [lang, source] = block;
  if (lang === "Note") return <aside className="note"><Inline text={source}/></aside>;
  return <Listing lang={lang} source={source}/>;
}
