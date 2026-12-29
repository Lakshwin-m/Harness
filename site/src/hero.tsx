import { brew } from "../pages.js";
import { Bars } from "./bars";
import { CopyButton } from "./copy";
import { StarNote } from "./github";
import { Icon } from "./icons";

export function Hero() {
  return <section className="hero wrap"><StarNote/>
    <div className="stage"><Bars/>
      <div className="hero-text">
        <h1>A tiny, fast, & token efficient harness for AI agents.</h1>
        <div className="actions">
          <div className="install"><code>{brew}</code><CopyButton source={brew} label="Copy install command"/></div>
          <a className="cta" href="#installation">Get started<Icon name="arrow"/></a>
        </div>
        <p><span>2.4 MB binary</span><i/><span>11 MB idle memory</span><i/><span>~8 ms to first output</span></p>
      </div>
    </div>
  </section>;
}
