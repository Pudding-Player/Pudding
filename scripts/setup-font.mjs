// 同一份 Pudding UI 字体源。Slint 使用 SFNT，字重范围与 Web 一致。
import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";

const ui = new URL("../packages/ui/", import.meta.url);
const subsetFont = createRequire(new URL("package.json", ui))("subset-font");
const source = await readFile(new URL("assets/fonts/NotoSansSC.ttf", ui));
const metadata = JSON.parse(
  (await readFile(new URL("assets/fonts/source.json", ui), "utf8")).replace(
    /^\uFEFF/,
    "",
  ),
);
if (createHash("sha256").update(source).digest("hex") !== metadata.sha256)
  throw new Error("Pudding UI 字体与清单不一致");
const glyphs = new Set();
for (let code = 32; code <= 255; code++) glyphs.add(String.fromCodePoint(code));
for (const path of process.argv.slice(2)) {
  for (const char of await readFile(path, "utf8")) {
    if (char.codePointAt(0) >= 256) glyphs.add(char);
  }
}
const font = await subsetFont(source, Array.from(glyphs).sort().join(""), {
  targetFormat: "sfnt",
  variationAxes: { wght: { min: 400, max: 700, default: 400 } },
  preserveNameIds: [0, 1, 2, 4, 6, 13, 14, 16, 17],
});
await writeFile(join(process.env.OUT_DIR, "pudding-setup.ttf"), font);
