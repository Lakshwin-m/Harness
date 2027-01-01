import { Icon } from "./icons";
import { InstallMethods } from "./install";

export function CallToAction() {
  return <section className="cta-band wrap" aria-labelledby="get-started">
    <div className="cta-panel">
      <p className="eyebrow"><i/>Get started</p>
      <h2 id="get-started">Try Harness in your terminal.</h2>
      <p>Install with Homebrew or the one-line script, connect a provider, and give it a task. The docs cover the CLI, the SDK and every flag in between.</p>
      <div className="actions">
        <InstallMethods/>
        <a className="cta" href="/docs">Read the docs<Icon name="arrow"/></a>
      </div>
    </div>
  </section>;
}
