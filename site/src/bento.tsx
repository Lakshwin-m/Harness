import { useEffect, useRef } from "react";
import gsap from "gsap";
import { Icon } from "./icons";
import { Inline } from "./content";

const providerRows = [
  ["ChatGPT", "plan login"],
  ["OpenAI", "api key"],
  ["Anthropic", "api key"],
  ["Vercel AI Gateway", "api key"],
  ["Local server", "models.json"]
];

const miniSteps = [
  ["Install", "brew install lakshwin/tap/harness"],
  ["Connect a provider", "/login"],
  ["Give it a task", `harness "How do I run the tests?"`]
];

export function Bento() {
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = root.current;
    if (!el || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    let observer: IntersectionObserver | undefined;

    const ctx = gsap.context(() => {
      const loops = new Map<Element, (gsap.core.Timeline | gsap.core.Tween)[]>();
      const register = (cell: Element, anims: (gsap.core.Timeline | gsap.core.Tween)[]) => {
        anims.forEach(anim => anim.pause());
        loops.set(cell, anims);
      };

      // Surfaces: fan of three product surfaces, gently floating and taking turns in front.
      const surfaces = el.querySelector(".cell-surfaces")!;
      const cards = gsap.utils.toArray<HTMLElement>(".surface-card", surfaces);
      const rotations = [-2.4, 1.8, -1.4];
      cards.forEach((card, i) => gsap.set(card, { rotation: rotations[i] ?? 0 }));
      const bob = gsap.to(cards, { y: "+=7", duration: 2.6, repeat: -1, yoyo: true, ease: "sine.inOut", stagger: { each: 0.35 } });
      const turn = gsap.timeline({ repeat: -1, repeatDelay: 0.3, defaults: { ease: "power2.inOut" } });
      cards.forEach((card, i) => {
        const at = i * 1.5;
        turn.to(card, { scale: 1.045, boxShadow: "0 30px 60px -24px rgba(23,18,38,.55)", duration: 0.45 }, at)
          .to(card, { scale: 1, boxShadow: "0 24px 50px -30px rgba(23,18,38,.5)", duration: 0.5 }, at + 1.05);
      });
      const transcript = gsap.utils.toArray<HTMLElement>(".sc-terminal .sc-line");
      const typing = gsap.fromTo(transcript, { opacity: 0, x: -5 }, { opacity: 1, x: 0, duration: 0.32, stagger: 0.22, ease: "power2.out", repeat: -1, repeatDelay: 2.2 });
      const wires = gsap.to(".sc-mcp .sc-wires path", { strokeDashoffset: -16, duration: 0.9, repeat: -1, ease: "none", stagger: 0.15 });
      const nodes = gsap.to(".sc-mcp .node:not(.core)", { scale: 1.12, duration: 1.1, repeat: -1, yoyo: true, ease: "sine.inOut", stagger: 0.25 });
      register(surfaces, [bob, turn, typing, wires, nodes]);

      // Providers: model switcher highlight glides through connected providers.
      const providers = el.querySelector(".cell-providers")!;
      const rows = gsap.utils.toArray<HTMLElement>(".provider-row", providers);
      const highlight = providers.querySelector<HTMLElement>(".provider-highlight")!;
      const providerCard = providers.querySelector<HTMLElement>(".provider-card")!;
      const chips = gsap.utils.toArray<HTMLElement>(".float-chip", providers);
      gsap.set(providerCard, { rotation: -3 });
      gsap.set(chips[0], { rotation: -9 });
      gsap.set(chips[1], { rotation: 7 });
      const cardSway = gsap.to(providerCard, { rotation: -1, y: -5, duration: 3, repeat: -1, yoyo: true, ease: "sine.inOut" });
      const chipOne = gsap.to(chips[0], { y: -8, duration: 2.2, repeat: -1, yoyo: true, ease: "sine.inOut" });
      const chipTwo = gsap.to(chips[1], { y: 7, duration: 2.6, repeat: -1, yoyo: true, ease: "sine.inOut" });
      const rowStep = rows[0]?.offsetHeight || 28;
      const switcher = gsap.timeline({ repeat: -1, repeatDelay: 0.9 });
      rows.forEach((row, i) => {
        const at = i * 0.95;
        switcher.to(highlight, { y: i * rowStep, duration: 0.32, ease: "power2.inOut" }, at)
          .call(() => rows.forEach((r, j) => r.classList.toggle("on", j === i)), undefined, at);
      });
      register(providers, [cardSway, chipOne, chipTwo, switcher]);

      // Control: approval prompt slides in, gets allowed, then the change is undone.
      const control = el.querySelector(".cell-control")!;
      const approval = control.querySelector<HTMLElement>(".approval-card")!;
      const allow = control.querySelector<HTMLElement>(".allow")!;
      const undo = control.querySelector<HTMLElement>(".undo-badge")!;
      const addLine = control.querySelector<HTMLElement>(".diff-line.add")!;
      const diff = control.querySelector<HTMLElement>(".diff-card")!;
      gsap.set(diff, { rotation: 1.5 });
      const diffBob = gsap.to(diff, { y: -4, duration: 2.8, repeat: -1, yoyo: true, ease: "sine.inOut" });
      const approvalLoop = gsap.timeline({ repeat: -1, repeatDelay: 0.8, defaults: { ease: "power2.out" } });
      approvalLoop.set(approval, { opacity: 0, y: 16, rotation: -3 })
        .to(approval, { opacity: 1, y: 0, duration: 0.5 })
        .to(allow, { scale: 0.93, duration: 0.14, yoyo: true, repeat: 1, ease: "power1.inOut" }, "+=0.35")
        .to(undo, { rotation: "-=360", duration: 0.65, ease: "back.out(1.5)" }, "+=0.25")
        .fromTo(addLine, { opacity: 1 }, { opacity: 0.35, duration: 0.35 }, "<")
        .to(approval, { opacity: 0, y: 14, rotation: 2, duration: 0.4 }, "+=0.55");
      register(control, [diffBob, approvalLoop]);

      // Steps: checkmarks pop in order as each quickstart step lights up.
      const stepsCell = el.querySelector(".cell-steps")!;
      const steps = gsap.utils.toArray<HTMLElement>(".mini-step", stepsCell);
      const stepsLoop = gsap.timeline({ repeat: -1, repeatDelay: 0.5 });
      steps.forEach((step, i) => {
        const at = i * 1.25;
        const check = step.querySelector(".ms-check")!;
        stepsLoop.call(() => steps.forEach((s, j) => s.classList.toggle("on", j === i)), undefined, at)
          .fromTo(check, { scale: 0.65, opacity: 0.35 }, { scale: 1, opacity: 1, duration: 0.3, ease: "back.out(2)" }, at)
          .to(check, { scale: 0.8, opacity: 0.5, duration: 0.3 }, at + 1.0);
      });
      register(stepsCell, [stepsLoop]);

      observer = new IntersectionObserver(entries => {
        entries.forEach(entry => {
          const anims = loops.get(entry.target) ?? [];
          if (entry.isIntersecting) anims.forEach(anim => anim.play());
          else anims.forEach(anim => anim.pause());
        });
      }, { threshold: 0.12 });
      gsap.utils.toArray<HTMLElement>(".bento-cell", el).forEach(cell => observer!.observe(cell));
    }, el);

    return () => {
      observer?.disconnect();
      ctx.revert();
    };
  }, []);

  return <div className="bento wrap" ref={root}>
    <article className="bento-cell cell-surfaces" aria-labelledby="surfaces">
      <div className="cell-top">
        <p className="bento-eyebrow"><i/>Interfaces</p>
        <h2 id="surfaces">One agent, three front doors.</h2>
      </div>
      <div className="surfaces-art" aria-hidden="true">
        <div className="surfaces-stage">
        <div className="surface-card sc-terminal">
          <div className="sc-bar"><span/><span/><span/><small>terminal</small></div>
          <div className="sc-body">
            <div className="sc-line"><b>$</b> harness --approvals ask</div>
            <div className="sc-line dim">● read_file  src/agent.rs</div>
            <div className="sc-line dim">● shell      cargo test</div>
            <div className="sc-line ok">  ok         42 tests passed</div>
            <div className="sc-cursor"/>
          </div>
        </div>
        <div className="surface-card sc-sdk">
          <div className="sc-bar"><span/><span/><span/><small>node.js sdk</small></div>
          <div className="sc-body">
            <div className="sc-line"><b>import</b> {"{ Harness }"} <b>from</b></div>
            <div className="sc-line"><em>"@lakshwin/harness-sdk"</em>;</div>
            <div className="sc-line dim">const client = await Harness.connect({"{"}</div>
            <div className="sc-line dim">  provider: <em>"openai"</em></div>
            <div className="sc-line dim">{"}"});</div>
          </div>
        </div>
        <div className="surface-card sc-mcp">
          <div className="sc-bar"><span/><span/><span/><small>agents & mcp</small></div>
          <div className="sc-nodes">
            <svg className="sc-wires" viewBox="0 0 200 108" preserveAspectRatio="none" aria-hidden="true">
              <path d="M100 54 L34 26"/><path d="M100 54 L166 28"/><path d="M100 54 L100 90"/>
            </svg>
            <span className="node core">H</span>
            <span className="node n1">ACP</span>
            <span className="node n2">MCP</span>
            <span className="node n3">-a</span>
          </div>
        </div>
        </div>
      </div>
      <p className="bento-desc">Same engine, same tools and the same provider settings — use Harness where you already work.</p>
      <div className="bento-links">
        <a href="/docs#cli">CLI</a><a href="/docs#sdk">SDK</a><a href="/docs#tools">MCP</a>
      </div>
    </article>

    <article className="bento-cell cell-providers" aria-labelledby="providers-landing">
      <div className="providers-art" aria-hidden="true">
        <div className="provider-card">
          <div className="provider-card-head"><i/>Choose a model</div>
          <ul className="provider-list">
            <li className="provider-highlight"/>
            {providerRows.map(([name, note], i) => <li className={`provider-row${i === 0 ? " on" : ""}`} key={name}>
              <span>{name}</span><small>{note}</small>
            </li>)}
          </ul>
        </div>
        <span className="float-chip chip-claude">Claude Code</span>
        <span className="float-chip chip-codex">Codex</span>
      </div>
      <p className="bento-eyebrow"><i/>Providers</p>
      <h2 id="providers-landing">Bring the model you already use.</h2>
      <p className="bento-desc">Connect as many providers as you like and switch mid-conversation with <code>/model</code>. Teammates can even run on Claude Code or Codex.</p>
      <a className="bento-link" href="/docs#providers">Models &amp; providers<Icon name="arrow"/></a>
    </article>

    <article className="bento-cell cell-control" aria-labelledby="control">
      <div className="control-art" aria-hidden="true">
        <div className="diff-card">
          <div className="diff-head"><span>src/agent.rs</span><span className="undo-badge"><Icon name="undo"/></span></div>
          <div className="diff-line del">- const end = args.len() - 1;</div>
          <div className="diff-line add">+ const end = args.len().saturating_sub(1);</div>
        </div>
        <div className="approval-card">
          <div className="approval-head"><span>Run command?</span><code>cargo test</code></div>
          <div className="approval-actions"><span className="allow">Allow once</span><span className="deny">Deny</span></div>
        </div>
      </div>
      <p className="bento-eyebrow"><i/>Control</p>
      <h2 id="control">Approvals you choose. Changes you can undo.</h2>
      <p className="bento-desc">Start in <code>ask</code>, <code>read</code>, <code>auto</code> or <code>yolo</code>. <code>/undo</code> restores files from the last turn, including command changes.</p>
      <a className="bento-link" href="/docs#commands">Commands &amp; flags<Icon name="arrow"/></a>
    </article>

    <article className="bento-cell cell-steps" aria-labelledby="steps">
      <p className="bento-eyebrow"><i/>Quickstart</p>
      <h2 id="steps">Up and running in three steps.</h2>
      <ol className="mini-steps">
        {miniSteps.map(([title, code], i) => <li className={`mini-step${i === 0 ? " on" : ""}`} key={title}>
          <span className="ms-n">{String(i + 1).padStart(2, "0")}</span>
          <span className="ms-body"><b>{title}</b><code>{code}</code></span>
          <span className="ms-check"><Icon name="check"/></span>
        </li>)}
      </ol>
      <p className="bento-desc">Install with Homebrew or the one-line script, connect a provider, and give it a task.</p>
      <a className="bento-link" href="/docs#installation">Read the docs<Icon name="arrow"/></a>
    </article>
  </div>;
}
