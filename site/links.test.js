import { readFileSync, existsSync } from "node:fs";
import test from "node:test";
import assert from "node:assert/strict";
import { pages } from "./pages.js";

const built = ["dist/index.html", "dist/docs/index.html"];

test("built pages and their assets exist", () => {
  for (const file of built) {
    const html = readFileSync(file, "utf8");
    assert.ok(html.includes("<astro-island"), file);
    for (const [, url] of html.matchAll(/(?:href|src)="([^"]+)"/g)) {
      if (!url.startsWith("/") || url.startsWith("//")) continue;
      const path = url.split(/[?#]/)[0].replace(/^\//, "");
      assert.ok(existsSync("dist/" + (path || ".")), url);
    }
  }
});

test("links to the site have a preview image", () => {
  for (const file of built) {
    const html = readFileSync(file, "utf8");
    const tag = name => html.match(new RegExp(`<meta (?:property|name)="${name}" content="([^"]+)"`))?.[1];
    assert.equal(tag("twitter:card"), "summary_large_image", file);
    assert.equal(tag("twitter:image"), tag("og:image"), file);
    const image = readFileSync("dist" + new URL(tag("og:image")).pathname);
    assert.equal(image.toString("latin1", 1, 4), "PNG");
    assert.deepEqual([image.readUInt32BE(16), image.readUInt32BE(20)].map(String), [tag("og:image:width"), tag("og:image:height")]);
  }
});

test("in-page links resolve and heading IDs are unique", () => {
  const slug = s => s.toLowerCase().replace(/[^a-z0-9]+/g, "-");
  const ids = pages.flatMap(([, id, , , ...sections]) => [id, ...sections.map(([name]) => `${id}-${slug(name)}`)]);
  assert.equal(new Set(ids).size, ids.length);
  for (const [, , , , ...sections] of pages) {
    for (const [, ...blocks] of sections) {
      for (const block of blocks) {
        if (typeof block !== "string") continue;
        for (const [, target] of block.matchAll(/\[[^\]]+\]\((\w+)\)/g)) assert.ok(ids.includes(target), target);
      }
    }
  }
});

test("landing links to docs anchors that exist on the docs page", () => {
  const landing = readFileSync("dist/index.html", "utf8");
  const docs = readFileSync("dist/docs/index.html", "utf8");
  const targets = [...landing.matchAll(/href="\/docs#([^"]+)"/g)].map(m => m[1]);
  assert.ok(targets.length > 0);
  for (const target of targets) assert.ok(docs.includes(`id="${target}"`), target);
});
