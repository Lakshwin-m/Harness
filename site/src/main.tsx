import { useEffect, useRef, useState } from "react";
import "../style.css";
import { Header, Footer } from "./navigation";
import { Search } from "./search";
import { Docs } from "./docs";
import { Hero } from "./hero";
import { Intro } from "./intro";
import { Bento } from "./bento";
import { Faq } from "./faq";
import { CallToAction } from "./cta";

function useSite() {
  const [theme, setTheme] = useState<"light" | "dark">("light");
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    setTheme(document.documentElement.dataset.theme === "dark" ? "dark" : "light");
  }, []);
  useEffect(() => {
    if (location.hash) requestAnimationFrame(() => document.getElementById(location.hash.slice(1))?.scrollIntoView());
  }, []);
  function toggleTheme() {
    const next = theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    try { localStorage.theme = next; } catch {}
    setTheme(next);
  }
  const openSearch = () => dialog.current?.showModal();
  return { onTheme: toggleTheme, onSearch: openSearch, dialog };
}

export function Landing() {
  const site = useSite();
  return <><a className="skip" href="#main">Skip to content</a>
    <Header base="/docs" {...site}/>
    <main id="main"><Hero/><Intro/><Bento/><Faq/><CallToAction/></main>
    <Footer base="/docs"/><Search dialogRef={site.dialog} base="/docs"/></>;
}

export function DocsApp() {
  const site = useSite();
  return <><a className="skip" href="#main">Skip to content</a>
    <Header {...site}/>
    <main id="main"><Docs onSearch={site.onSearch}/></main>
    <Footer/><Search dialogRef={site.dialog}/></>;
}
