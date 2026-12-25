// Draws the icon of the Windows programs from the logo (`web/public/logo.svg`, the one source) into
// `crates/hangar-backup-protocol/program.ico`, which the build scripts put into each program. Run it
// after a change of the logo, with the browser of tools/readme-shots:
//
//   node tools/program-icon.mjs
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";

import { findBrowser, launchBrowser } from "./readme-shots/browser.mjs";
import { optimizePng } from "./readme-shots/png.mjs";

const REPO = path.resolve(import.meta.dirname, "..");
const WORK = path.join(REPO, "tests/.tmp/program-icon");
// What the Explorer, the taskbar and the question of Windows ask for, at each usual scale.
const SIZES = [16, 20, 24, 32, 40, 48, 64, 256];
// Below this the small cream mark is only a smudge, as for the icon beside the clock (tray/build.rs).
const DETAIL_FROM = 24;
const DETAIL_FILL = 'fill="#f2e3c6"';

const logo = readFileSync(path.join(REPO, "web/public/logo.svg"), "utf8");
if (logo.split("\n").filter((line) => line.includes(DETAIL_FILL)).length !== 1)
  throw new Error("The logo has its cream mark on one line.");

/** The logo in the page, as a PNG with a transparent ground. */
async function draw(page, size) {
  const lines = logo.split("\n");
  const svg = lines.filter((line) => size >= DETAIL_FROM || !line.includes(DETAIL_FILL)).join("\n");
  const source = `data:image/svg+xml;base64,${Buffer.from(svg).toString("base64")}`;
  const url = await page.evaluate(`(async () => {
    const image = new Image();
    image.src = ${JSON.stringify(source)};
    await image.decode();
    const canvas = new OffscreenCanvas(${size}, ${size});
    const context = canvas.getContext("2d");
    context.imageSmoothingQuality = "high";
    context.drawImage(image, 0, 0, ${size}, ${size});
    const bytes = new Uint8Array(await (await canvas.convertToBlob()).arrayBuffer());
    return btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(""));
  })()`);
  return optimizePng(Buffer.from(url, "base64"));
}

/** An ICO file: a header, one entry of 16 bytes for each picture, then the pictures. */
function iconFile(pictures) {
  const head = Buffer.alloc(6 + 16 * pictures.length);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(pictures.length, 4);
  let offset = head.length;
  pictures.forEach(({ size, png }, index) => {
    const at = 6 + 16 * index;
    head.writeUInt8(size % 256, at); // 0 stands for 256.
    head.writeUInt8(size % 256, at + 1);
    head.writeUInt16LE(1, at + 4);
    head.writeUInt16LE(32, at + 6);
    head.writeUInt32LE(png.length, at + 8);
    head.writeUInt32LE(offset, at + 12);
    offset += png.length;
  });
  return Buffer.concat([head, ...pictures.map(({ png }) => png)]);
}

rmSync(WORK, { recursive: true, force: true });
mkdirSync(WORK, { recursive: true });
const page = await launchBrowser(findBrowser(), path.join(WORK, "profile"));
try {
  const pictures = [];
  for (const size of SIZES) pictures.push({ size, png: await draw(page, size) });
  const file = iconFile(pictures);
  writeFileSync(path.join(REPO, "crates/hangar-backup-protocol/program.ico"), file);
  console.log(`${pictures.length} sizes, ${file.length} bytes`);
} finally {
  await page.close();
}
