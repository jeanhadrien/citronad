// Loads web/dist in headless Chrome and waits for the Luau smoke test's log.
// Needs `npm i --no-save playwright-core@1` and an installed Chrome.
import { createReadStream, existsSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const dist = fileURLToPath(new URL("./dist", import.meta.url));
const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm" };

const server = createServer((req, res) => {
  const path = normalize(new URL(req.url, "http://localhost").pathname);
  const file = join(dist, path.endsWith("\\") || path.endsWith("/") ? "index.html" : path);
  if (!existsSync(file)) return res.writeHead(404).end();
  res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" });
  createReadStream(file).pipe(res);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));

const browser = await chromium.launch({
  channel: "chrome",
  // The game renders with WebGL2; CI runners have no GPU.
  args: ["--enable-unsafe-swiftshader"],
});
const page = await browser.newPage();
const lines = [];
page.on("console", (msg) => lines.push(msg.text()));
page.on("pageerror", (err) => lines.push(`pageerror: ${err.message}`));
await page.goto(`http://127.0.0.1:${server.address().port}/?CITRONAD_TELEMETRY=off`);

const deadline = Date.now() + 60_000;
const found = () => lines.find((l) => l.includes("luau smoke test"));
while (!found() && Date.now() < deadline) await page.waitForTimeout(200);
// Some more frames: a trap right after startup must fail the check too.
await page.waitForTimeout(3000);

await browser.close();
server.close();

const result = found();
const crashed = lines.some((l) => /panicked|RuntimeError|LinkError|CompileError/.test(l));
if (!result?.includes("42,100,done") || crashed) {
  console.error(lines.join("\n"));
  process.exit(1);
}
console.log(result);
