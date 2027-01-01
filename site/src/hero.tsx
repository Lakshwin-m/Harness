import { Bars } from "./bars";
import { StarNote } from "./github";
import { Icon } from "./icons";
import { InstallMethods } from "./install";

export function Hero() {
  return <section className="hero wrap"><StarNote/>
    <div className="stage"><Bars/>
      <div className="hero-text">
        <p className="eyebrow"><i/>Rust · terminal · Node.js</p>
        <h1>A tiny, fast, & token efficient harness for AI agents.</h1>
        <p className="tagline">Give it a task in your terminal or your app. It reads code, edits files and runs commands — and shows you every step.</p>
        <div className="actions">
          <InstallMethods/>
          <a className="cta" href="/docs#installation">Get started<Icon name="arrow"/></a>
        </div>
        <p className="stats"><span>2.4 MB binary</span><i/><span>11 MB idle memory</span><i/><span>~8 ms to first output</span></p>
      </div>
    </div>
  </section>;
}
