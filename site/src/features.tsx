import { Inline } from "./content";
import { Icon } from "./icons";

// Icon, name, description and the section with more.
const features = [
  ["plug", "Every provider in one session", "Type `/login` to sign in with ChatGPT or paste an API key. `/model` lists the models of everything you’ve connected.", "providers"],
  ["users", "A team of agents", "Use `/team` to add a reviewer, tester or your own role. Each can run on a different model, or on Claude Code or Codex.", "team"],
  ["activity", "Progress as it happens", "See its thinking, the file being written and command output live. It notifies you when it’s done or needs you.", "cli"],
  ["undo", "Undo for file changes", "`/undo` puts back your project’s files as they were before the last turn, including changes made by commands.", "undo"],
  ["server", "Fix a server over SSH", "`harness ssh user@server` works there for one session, then removes itself. Your keys stay on your computer.", "ssh"],
  ["search", "Web search", "Looks up current docs and errors through Exa. No key needed to start.", "websearch"],
  ["globe", "Browser control", "Start with `--browser` to let it open pages, click and type in an isolated Chrome.", "browser"],
  ["box", "Your own tools", "Connect MCP servers, or embed the same agent in a Node.js app with the SDK.", "tools"],
];

export function Features() {
  return <section className="features" aria-labelledby="features">
    <div className="section-head">
      <p className="eyebrow"><i/>Capabilities</p>
      <h2 id="features">What it does</h2>
      <p>Eight things that make long sessions easier, without turning the agent into a black box.</p>
    </div>
    <ul>{features.map(([icon, name, text, page]) => <li key={page}>
      <span className="feature-icon"><Icon name={icon}/></span>
      <h3><a href={`/docs#${page}`}>{name}</a></h3>
      <p><Inline text={text}/></p>
      <a className="feature-link" href={`/docs#${page}`}>Learn more<Icon name="arrow"/></a>
    </li>)}</ul>
  </section>;
}
