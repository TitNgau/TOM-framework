#!/usr/bin/env node
import { spawn, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { performance } from "node:perf_hooks";
import { once } from "node:events";

const manifest = {
  id: "tom.chromium", version: "1", implementation: "1", kind: "visual",
  format: "rgba8-srgb", max_samples: 1,
};

const require = createRequire(import.meta.url);
const digest = bytes => createHash("sha256").update(bytes).digest("hex");

function load(relative, expected) {
  if (path.basename(relative) !== relative || !/^[a-z0-9.-]+$/.test(relative)) {
    throw new Error("invalid resource name");
  }
  const bytes = readFileSync(relative);
  if (digest(bytes) !== expected) throw new Error("copied asset digest mismatch");
  return bytes;
}

function treeRss(root) {
  const rows = execFileSync("/bin/ps", ["-axo", "pid=,ppid=,rss="], { encoding: "utf8" })
    .trim().split("\n").map(line => line.trim().split(/\s+/).map(Number));
  const tree = new Set([root]);
  for (let changed = true; changed;) {
    changed = false;
    for (const [pid, parent] of rows) {
      if (tree.has(parent) && !tree.has(pid)) {
        tree.add(pid);
        changed = true;
      }
    }
  }
  return rows.reduce((total, [pid, , rss]) => total + (tree.has(pid) ? rss : 0), 0);
}

async function render(request) {
  const modules = process.env.TOM_F4_NODE_MODULES;
  if (!modules || !process.env.TOM_F4_CHROME) throw new Error("configure the local Chromium and Node modules");
  const { connect, PipeTransport } = require(path.join(modules, "puppeteer-core"));
  const { PNG } = require(path.join(modules, "pngjs"));
  const started = performance.now();
  const args = [
    "--headless=new", "--remote-debugging-pipe", "--no-first-run",
    "--no-default-browser-check", "--disable-background-networking", "--disable-component-update",
    "--disable-sync", "--metrics-recording-only", "--disable-extensions",
    "--disable-breakpad", "--disable-crash-reporter",
    "--hide-scrollbars", "--force-color-profile=srgb", "--disable-dev-shm-usage",
    `--user-data-dir=${path.resolve("chromium-profile")}`, "about:blank",
  ];
  // fd 3/4 carry DevTools traffic locally. The browser inherits the worker process group.
  const child = spawn(process.env.TOM_F4_CHROME, args, {
    stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"],
  });
  const exited = once(child, "exit");
  if (child.pid) console.error(`tom.chromium started pid=${child.pid}`);
  let browser;
  try {
    browser = await connect({ transport: new PipeTransport(child.stdio[3], child.stdio[4]), protocolTimeout: 20000 });
    const engine = await browser.version();
    if (engine !== request.engine) throw new Error(`incompatible engine: ${engine}`);
    const context = await browser.createBrowserContext();
    const page = await context.newPage();
    await page.setViewport({ width: request.width, height: request.height, deviceScaleFactor: 1 });
    const violations = [];
    page.on("pageerror", error => violations.push(error.message));
    await page.setRequestInterception(true);
    page.on("request", incoming => {
      const url = incoming.url();
      const local = url === "about:blank" || url.startsWith("data:");
      if (!local) violations.push("component attempted undeclared access");
      void (local ? incoming.continue() : incoming.abort()).catch(() => {});
    });
    await page.setContent(`<!doctype html><meta charset="utf-8">
      <meta http-equiv="Content-Security-Policy"
        content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; base-uri 'none'; form-action 'none';">
      <style>html,body{margin:0;padding:0;background:transparent;overflow:hidden} *,*::before,*::after{animation:none!important;transition:none!important}</style>
      <main id="scene"></main>`);
    await page.evaluate(() => {
      window.tomViolations = [];
      document.addEventListener("securitypolicyviolation", () => window.tomViolations.push("component CSP violation"));
      window.fetch = () => {
        window.tomViolations.push("component attempted network fetch");
        return Promise.reject(new Error("network fetch is outside the component contract"));
      };
    });
    await page.addScriptTag({ content: load(request.entry, request.entry_sha256).toString("utf8") });
    const packed = request.resources.map(record => ({
      name: record.name, mime: record.mime,
      url: `data:${record.mime};base64,${load(record.file, record.sha256).toString("base64")}`,
    }));
    const resourcesLoaded = await page.evaluate(async (component, packed) => {
      const assets = Object.create(null);
      const loaded = [];
      for (const [index, resource] of packed.entries()) {
        if (resource.mime === "font/ttf") {
          const family = `TOMAssetFont${index}`;
          const font = await new FontFace(family, `url("${resource.url}")`).load();
          document.fonts.add(font);
          assets[resource.name] = family;
          loaded.push({ name: resource.name, status: font.status });
        } else {
          const image = new Image();
          image.src = resource.url;
          await image.decode();
          assets[resource.name] = image;
          loaded.push({ name: resource.name, width: image.naturalWidth, height: image.naturalHeight });
        }
      }
      await document.fonts.ready;
      if (typeof window.tomMount !== "function") throw new Error("missing tomMount");
      window.tomSeek = window.tomMount({
        root: document.getElementById("scene"), assets,
        parameters: component.parameters, width: component.width, height: component.height,
      });
      if (typeof window.tomSeek !== "function") throw new Error("missing finite seek function");
      return loaded;
    }, { parameters: request.parameters, width: request.width, height: request.height }, packed);
    const bootMs = performance.now() - started;
    let browserPeakKiB = treeRss(child.pid);
    let workerPeakKiB = process.memoryUsage().rss / 1024;
    const measurements = [], frames = [];
    for (const time of request.times_us) {
      const tick = performance.now();
      await page.evaluate(async (time) => {
        await window.tomSeek(time);
        await document.fonts.ready;
      }, time);
      const png = Buffer.from(await page.screenshot({ type: "png", omitBackground: true }));
      const frame = PNG.sync.read(png);
      if (frame.width !== request.width || frame.height !== request.height || frame.data.length !== 4 * frame.width * frame.height) {
        throw new Error("bad RGBA frame");
      }
      const blocked = await page.evaluate(() => window.tomViolations[0]);
      if (blocked || violations.length) throw new Error(blocked ?? violations[0]);
      frames.push(frame.data);
      measurements.push({ time_us: time, ms: performance.now() - tick, png_bytes: png.length });
      browserPeakKiB = Math.max(browserPeakKiB, treeRss(child.pid));
      workerPeakKiB = Math.max(workerPeakKiB, process.memoryUsage().rss / 1024);
    }
    const metadata = Buffer.from(JSON.stringify({
      width: request.width, height: request.height, format: "rgba8-srgb", engine,
      times_us: request.times_us, entry_sha256: request.entry_sha256, resources: request.resources,
      loaded: resourcesLoaded, boot_ms: bootMs, frames: measurements,
      browser_peak_kib: browserPeakKiB, worker_peak_kib: workerPeakKiB, browser_pid: child.pid,
    }));
    const prefix = Buffer.alloc(4);
    prefix.writeUInt32LE(metadata.length);
    return [prefix, metadata, ...frames];
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
    await exited.catch(() => {});
  }
}

async function main() {
  if (process.argv[2] === "describe") {
    process.stdout.write(JSON.stringify(manifest));
    return;
  }
  if (process.argv[2] !== "frames") throw new Error("expected describe or frames");
  const data = [];
  for await (const chunk of process.stdin) data.push(chunk);
  const frames = await render(JSON.parse(Buffer.concat(data)));
  // Await writes to respect pipe backpressure.
  for (const frame of frames) {
    if (!process.stdout.write(frame)) await once(process.stdout, "drain");
  }
}
main().catch(error => { console.error(`tom.chromium: ${error.message}`); process.exitCode = 1; });
