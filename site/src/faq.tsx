import { Inline } from "./content";

const questions = [
  ["What is Harness?", "Harness is a fast, minimal coding agent written in Rust. It runs in your terminal or inside Node.js apps through the SDK, and the same engine powers both. Give it a task and a working directory; it searches files, inspects code, proposes edits and runs commands until it can answer."],
  ["Which models can I use?", "Sign in with ChatGPT or paste a key for OpenAI, Anthropic or Vercel AI Gateway. You can also point Harness at a local tool-capable Chat Completions server in `~/.harness/models.json`. Use `/model` to list everything you’ve connected and switch mid-session."],
  ["Do I need Node.js?", "Not for the CLI: Harness is a native Rust binary with no extra runtime. Node.js 20 or later is needed for the SDK, and only for optional browser control (`--browser`) or the SDK examples."],
  ["Can I undo its changes?", "Yes. `/undo` in a session, or `harness undo`, restores your project’s files to how they were before the last turn, including changes made by commands. `redo` takes that back and `restore` lists saved states. It needs Git installed, and saves ignored files such as `.env` unencrypted unless you pass `--no-undo`."],
  ["Are my API keys safe?", "Keys are saved in `~/.harness/keys.json`, readable only by you, and a key in your environment wins over a saved one. Over SSH, model requests go back through your computer, which adds the key — the server never sees it. Approval rules are not a sandbox, so use trusted projects."],
  ["Where can I get help?", "Browse the [documentation](/docs), or open an issue on [GitHub](https://github.com/lakshwin/Harness). Harness is developed in the open, and bug reports and ideas are welcome."],
];

export function Faq() {
  return <section className="faq wrap" aria-labelledby="faq">
    <div className="section-head">
      <p className="eyebrow"><i/>Questions</p>
      <h2 id="faq">Good to know.</h2>
    </div>
    <div className="faq-list">{questions.map(([question, answer], i) => <details key={question} open={i === 0}>
      <summary>{question}</summary>
      <p><Inline text={answer}/></p>
    </details>)}</div>
  </section>;
}
