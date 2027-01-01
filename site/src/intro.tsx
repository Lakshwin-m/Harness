import { Benchmark } from "./benchmark";
import { Features } from "./features";
import { Showcase } from "./showcase";

// Landing sections between the hero and the docs: why it's small, a session, what it does and the benchmark.
export function Intro() {
  return <div className="intro wrap">
    <p className="statement">Harness is written in Rust and runs in your terminal or inside your apps. On an Apple silicon Mac the binary is <b>2.4 MB</b>, about <b>128× smaller</b> than Claude Code (310 MB). An open session uses <b>11 MB</b> of memory, <b>13× less</b> than Claude Code and 7× less than Codex. It shows its first output in <b>~8 ms</b>, about <b>7× faster</b> than Claude Code.</p>
    <Showcase/>
    <Features/>
    <Benchmark/>
  </div>;
}
