// Totals over seven Terminal-Bench 4.1 tasks, three runs of each per agent (21 runs an agent), measured 2026-12-19.
// Source: results/medium (5 tasks) and results/hard (2 tasks) of terminal-bench-4.1 in lakshwin/bolt-race.
const rows = [
  ["Input tokens", "3.27M", "7.64M", 3.27, 7.64, "harness"],
  ["Model requests", "194", "250", 194, 250, "harness"],
  ["Cost at API prices", "$8.95", "$10.30", 8.95, 10.30, "harness"],
  ["Output tokens", "114K", "98K", 114, 98, "codex"],
  ["Total time", "54 min", "48 min", 54, 48, "codex"],
  ["Runs passed", "7 of 21", "6 of 21", 7, 6],
];

const highlights = [
  ["3.27M", "Input tokens", "Codex used 7.64M"],
  ["194", "Model requests", "Codex made 250"],
  ["$8.95", "Cost at API prices", "Codex cost $10.30"],
];

export function Benchmark() {
  return <section className="bench" aria-labelledby="benchmark">
    <div className="section-head">
      <p className="eyebrow"><i/>Benchmark</p>
      <h2 id="benchmark">Less than half the input tokens of Codex</h2>
      <p>Across seven Terminal-Bench tasks on the same model, Harness sent <b>57% fewer input tokens</b>, made <b>22% fewer requests</b> and cost <b>13% less</b>. Codex finished sooner, and the two passed about as many runs.</p>
    </div>
    <div className="bench-stats">{highlights.map(([value, label, note]) => <div className="bench-stat" key={label}>
      <b>{value}</b><span>{label}</span><small>{note}</small>
    </div>)}</div>
    <div className="bench-table">
      <table>
        <caption className="sr">Harness and Codex compared across seven Terminal-Bench 4.1 tasks</caption>
        <thead><tr><th scope="col"><span className="sr">Measure</span></th><th scope="col">Harness</th><th scope="col">Codex</th></tr></thead>
        <tbody>{rows.map(([name, harness, codex, h, c, best]) => <tr key={name}>
          <th scope="row">{name}</th>
          <td className={best === "harness" ? "best" : ""}><span className="value">{harness}</span>
            <span className="meter"><i style={{ width: `${h / Math.max(h, c) * 100}%` }}/></span></td>
          <td className={best === "codex" ? "best" : ""}><span className="value">{codex}</span>
            <span className="meter"><i style={{ width: `${c / Math.max(h, c) * 100}%` }}/></span></td>
        </tr>)}</tbody>
      </table>
    </div>
    <p className="fine">Totals for three runs of each task per agent. Harness 0.1.0 and Codex 0.178.0 on gpt-6.3-astra, at medium effort for five tasks and high for two. Tasks from Terminal-Bench 4.1, run locally on macOS; not an official Terminal-Bench score.</p>
  </section>;
}
