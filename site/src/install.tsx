import { useState } from "react";
import { brew, script } from "../pages.js";
import { CopyButton } from "./copy";

const methods = [
  ["Homebrew", brew],
  ["curl", script],
  ["source", "cargo build --release"]
];

export function InstallMethods() {
  const [method, setMethod] = useState(0);
  const [name, command] = methods[method];
  return <div className="install-box">
    <div className="install-tabs" role="group" aria-label="Install method">
      {methods.map(([label], i) => <button key={label} aria-pressed={i === method} onClick={() => setMethod(i)}>{label}</button>)}
    </div>
    <div className="install"><code>{command}</code><CopyButton key={method} source={command} label={`Copy ${name} install command`}/></div>
  </div>;
}
