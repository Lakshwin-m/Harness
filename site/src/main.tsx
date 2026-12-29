import { useEffect, useRef, useState } from "react";
import "../style.css";
import { Header, Footer } from "./navigation";
import { Search } from "./search";
import { Docs } from "./docs";
import { Hero } from "./hero";

export function App() {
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
  return <><Header onTheme={toggleTheme} onSearch={openSearch}/>
    <main><Hero/><Docs onSearch={openSearch}/></main><Footer/><Search dialogRef={dialog}/></>;
}
