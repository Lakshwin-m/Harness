import { Icon } from "./icons";

const points = [
  ["See every step", "Thinking, file writes and command output stream live, so you always know what the agent is doing."],
  ["Stay in control", "Choose how much to approve, switch providers mid-session, and undo any turn that changed your files."],
  ["Take it anywhere", "One small binary for your terminal, for a server over SSH, or embedded in Node.js with the SDK."]
];

export function Showcase() {
  return <div className="showcase">
    <figure className="terminal" aria-label="Example Harness session fixing a failing test">
      <div className="term-bar" aria-hidden="true"><i/><i/><i/><span>~/project — harness</span></div>
      <div className="term-body" aria-hidden="true">
        <div><span className="tp">$</span> <span className="tc">harness</span> <span className="tstr">"Why are the tests failing?"</span></div>
        <div className="tgap"/>
        <div><span className="tok">● read_file</span>  <span className="tdim">src/agent.rs</span></div>
        <div><span className="tok">● shell</span>      <span className="tdim">cargo test</span></div>
        <div><span className="terr">  FAILED</span>      <span className="tdim">parse_handles_empty_args</span></div>
        <div><span className="tok">● edit_file</span>  <span className="tdim">src/agent.rs</span> <span className="tadd">+2 −1</span></div>
        <div><span className="tok">● shell</span>      <span className="tdim">cargo test</span></div>
        <div><span className="tgood">  ok</span>          <span className="tdim">42 tests passed</span></div>
        <div className="tgap"/>
        <div><span className="tp">●</span> <span className="tc">Fixed.</span> <span className="tdim">The parser sliced past the end of an empty argument list.</span></div>
        <div><span className="tcur">▍</span></div>
      </div>
      <div className="term-status" aria-hidden="true"><span className="tdot"/>openai · gpt-6.2-sol<span className="tpush">approvals auto</span></div>
    </figure>
    <div className="showcase-copy">
      <p className="eyebrow"><i/>A session, start to finish</p>
      <h2>A coding agent that shows its work.</h2>
      <ul>{points.map(([title, text], i) => <li key={title}>
        <span className="point-n">{String(i + 1).padStart(2, "0")}</span>
        <div><b>{title}</b><p>{text}</p></div>
      </li>)}</ul>
      <a className="text-link" href="#features">See everything it does<Icon name="arrow"/></a>
    </div>
  </div>;
}
