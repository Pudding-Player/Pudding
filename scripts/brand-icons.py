"""从品牌 SVG 同步 Web、Windows 和 Android 的头像资源。"""
from base64 import b64decode
from io import BytesIO
import json
import os
from pathlib import Path
from shutil import which
import subprocess
from xml.etree import ElementTree

from PIL import Image, ImageColor

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "assets/brand/avatar.svg"
WEB = ROOT / "packages/ui/src/brand"
ICON_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
TRAY_VECTOR_SIZES = tuple(range(28, 81, 4))
# 小尺寸各自绘制像素，保留蝴蝶结、刘海、蓝眼和酒红缎带。
TRAY_PIXELS = {
    16: (
        "................",
        "......WW........",
        ".....WWWD.......",
        "...DWWWWDDDD....",
        "...WWWWDWWWWD...",
        "..DWWDHHHDWWWD..",
        "..DDHHHDHHDWDD..",
        "..DHHHHDHHHDHD..",
        "..DHHDDHHHHDHR..",
        ".DHHHFFHHDFFHRR.",
        ".DHHDDBHDDBDHRV.",
        ".DHHDSLHFSLHDRV.",
        "..DHHFFPFFHHDRV.",
        "...DHSFFFFHH....",
        "....DDFFFDH.....",
        "................",
    ),
    20: (
        "....................",
        "........WW..........",
        ".......WWWWD........",
        "......DWWWWWD.......",
        "....DDWWWWDDDDDDD...",
        "...DWWWWDHHHWWWWD...",
        "...DWWDHHHHHHWWWWD..",
        "..DDDDHHHDHHHHDWWD..",
        "..DHHHHHHDHHHHDWDD..",
        "..DHHHHHDDHHHHHDHR..",
        "..DHHHDHHHHHHDHHHR..",
        ".DHHHDHHHHHHHDHHHRR.",
        ".DHHHDFFHHHHDFHHRRR.",
        ".DHHDDFFFHHHFFHHHRV.",
        ".DHHHDDDBHHDDDBHHRV.",
        "..DHHFFBBHFFFBBHHDV.",
        "..DHHFLLHFFFFLLHHDV.",
        "...DHHFFFFPSFFHHDD..",
        "....DHHDFFFHDHD.....",
        "....................",
    ),
    24: (
        "........................",
        "..........WW............",
        ".........WWWWD..........",
        "........DWWWWWWD........",
        ".......DWWWWWWWWD.......",
        "....DDWWWWWDWWWWDDDD....",
        "...DWWWWWDHHHHWWWWWWD...",
        "...DWWWWDHHHHHHHWWWWD...",
        "...DWWDHHHHHDHHHHWWWWD..",
        "...DDHHHHHHHDHHHHHDWWD..",
        "..DHHHHHHHHDHHHHHHDDDD..",
        "..DHHHHHHHDDHHHHDHHHRR..",
        "..DHHHHHDHHHHHHHDHHHRR..",
        ".DHHHHHDHHHHHHHDHHHHRVR.",
        ".DHHHHHDFFHHHHHDFHHHRVR.",
        ".DHHHHDFFFHHHHHFFFHHRVV.",
        ".DHHDDDFFHHHHHDDFFHDHVV.",
        ".DHHHDDDBBHHDDDBBBHHHVV.",
        "..DHHFFBBLHFFFBBLBHHDVV.",
        "..DHHFFLLFHFFFLBLHHHDV..",
        "...DHHFFFSPFFSFFHHHD....",
        "....DHHFFFFFSFHHHDD.....",
        "......DHHDDDHDHD........",
        "........................",
    ),
}
TRAY_PALETTE = {
    ".": "#00000000",
    "D": "#473D3C",
    "H": "#B09891",
    "W": "#F2E4DD",
    "F": "#FAE8E0",
    "S": "#EBCBC2",
    "P": "#F5B4AA",
    "R": "#8F3146",
    "V": "#712E3D",
    "B": "#476398",
    "L": "#6D8EC4",
}
SVG = "{http://www.w3.org/2000/svg}"
ANDROID = "{http://schemas.android.com/apk/res/android}"
AAPT = "{http://schemas.android.com/aapt}"
ElementTree.register_namespace("android", ANDROID[1:-1])
ElementTree.register_namespace("aapt", AAPT[1:-1])

RENDER = r"""
import { chromium } from "playwright";

const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  const images = await page.evaluate(async ({ markup, iconSizes, traySizes }) => {
    const xml = new DOMParser().parseFromString(markup, "image/svg+xml");
    if (xml.querySelector("parsererror")) throw new Error("Invalid brand SVG");
    const root = xml.documentElement;
    const viewBox = root.getAttribute("viewBox");
    const [x, y, width, height] = viewBox.split(/\s+/).map(Number);
    const sourceSize = Number(root.getAttribute("width"));

    async function raster(size, box) {
      root.setAttribute("viewBox", box);
      root.setAttribute("width", size);
      root.setAttribute("height", size);
      const image = new Image();
      image.src = "data:image/svg+xml," + encodeURIComponent(
        new XMLSerializer().serializeToString(root),
      );
      await image.decode();
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = size;
      canvas.getContext("2d", { willReadFrequently: true }).drawImage(image, 0, 0);
      return canvas;
    }

    const source = await raster(sourceSize, viewBox);
    const pixels = source.getContext("2d").getImageData(0, 0, sourceSize, sourceSize).data;
    let left = sourceSize, top = sourceSize, right = 0, bottom = 0;
    for (let row = 0; row < sourceSize; row += 1) {
      for (let col = 0; col < sourceSize; col += 1) {
        if (pixels[(row * sourceSize + col) * 4 + 3] <= 1) continue;
        left = Math.min(left, col);
        right = Math.max(right, col + 1);
        top = Math.min(top, row);
        bottom = Math.max(bottom, row + 1);
      }
    }
    if (left >= right || top >= bottom) throw new Error("Empty brand SVG");
    const visibleWidth = (right - left) * width / sourceSize;
    const visibleHeight = (bottom - top) * height / sourceSize;
    const visibleSide = Math.max(visibleWidth, visibleHeight);
    const centeredBox = side => [
      x + (left + right) * width / (2 * sourceSize) - side / 2,
      y + (top + bottom) * height / (2 * sourceSize) - side / 2,
      side, side,
    ].join(" ");
    const compactBox = centeredBox(visibleSide * 256 / 248);
    const png = canvas => canvas.toDataURL("image/png").split(",")[1];
    const icons = [];
    for (const size of iconSizes) icons.push(png(await raster(size, compactBox)));
    const tray = [];
    for (const size of traySizes) {
      const margin = size < 48 ? 1 : 2;
      const box = centeredBox(visibleSide * size / (size - 2 * margin));
      tray.push(png(await raster(size, box)));
    }
    return { icons, tray, web: png(await raster(256, viewBox)), setup: png(await raster(512, viewBox)) };
  }, brand);
  process.stdout.write(JSON.stringify(images));
} finally {
  await browser.close();
}
"""


def render_bitmaps(source):
    temp = ROOT / "target/tmp"
    temp.mkdir(parents=True, exist_ok=True)
    pnpm = which("pnpm")
    if not pnpm:
        raise RuntimeError("请先配置项目的 pnpm 环境")
    brand = json.dumps({
        "markup": source.decode("utf-8"),
        "iconSizes": ICON_SIZES,
        "traySizes": TRAY_VECTOR_SIZES,
    })
    rendered = subprocess.run(
        [pnpm, "exec", "node", "--input-type=module"],
        input=f"const brand = {brand};\n{RENDER}",
        cwd=ROOT,
        env={**os.environ, **dict.fromkeys(("TEMP", "TMP", "TMPDIR"), str(temp))},
        stdout=subprocess.PIPE,
        encoding="utf-8",
        check=True,
    )
    return json.loads(rendered.stdout)


def android_attributes(**attributes):
    return {ANDROID + key: value for key, value in attributes.items()}


def android_drawable(source):
    x, y, width, height = source.attrib["viewBox"].split()
    if (x, y) != ("0", "0") or width != height:
        raise ValueError("品牌 SVG 需要以 0 0 为原点的方形视口")
    vector = ElementTree.Element("vector", android_attributes(
        width="108dp", height="108dp", viewportWidth=width, viewportHeight=height,
    ))
    gradients = {item.attrib["id"]: item for item in source.findall(f"{SVG}defs/{SVG}linearGradient")}
    for item in source:
        if item.tag in (SVG + "title", SVG + "defs"):
            continue
        if item.tag != SVG + "path" or item.attrib.keys() != {"fill", "d"}:
            raise ValueError("品牌 SVG 需要已展开的填色路径")
        fill = item.attrib["fill"]
        path = ElementTree.SubElement(vector, "path", android_attributes(pathData=item.attrib["d"]))
        if fill.startswith("#"):
            path.set(ANDROID + "fillColor", fill)
            continue
        gradient = gradients[fill.removeprefix("url(#").removesuffix(")")]
        stops = gradient.findall(SVG + "stop")
        if gradient.get("gradientUnits") != "userSpaceOnUse" or [
            stop.get("offset", "0") for stop in stops
        ] != ["0", "1"]:
            raise ValueError("品牌 SVG 的线性渐变需要绝对坐标及两个端点")
        attribute = ElementTree.SubElement(path, AAPT + "attr", {"name": "android:fillColor"})
        ElementTree.SubElement(attribute, "gradient", android_attributes(
            type="linear", startX=gradient.attrib["x1"], startY=gradient.attrib["y1"],
            endX=gradient.attrib["x2"], endY=gradient.attrib["y2"],
            startColor=stops[0].attrib["stop-color"], endColor=stops[1].attrib["stop-color"],
        ))
    ElementTree.indent(vector, space="    ")
    return ElementTree.tostring(vector, encoding="utf-8", xml_declaration=True) + b"\n"


def tray_pixel_frames():
    colors = {key: ImageColor.getcolor(value, "RGBA") for key, value in TRAY_PALETTE.items()}
    for size, rows in TRAY_PIXELS.items():
        if len(rows) != size or any(len(row) != size for row in rows):
            raise ValueError(f"托盘像素稿的行列数与 {size}px 尺寸不一致")
        frame = Image.new("RGBA", (size, size))
        frame.putdata([colors[pixel] for row in rows for pixel in row])
        yield frame


def encode_ico(frames):
    ico = BytesIO()
    frames[-1].save(
        ico, format="ICO", sizes=[frame.size for frame in frames], append_images=frames[:-1],
    )
    return ico.getvalue()


def main():
    source = SOURCE.read_bytes()
    android = android_drawable(ElementTree.fromstring(source))
    rendered = render_bitmaps(source)
    frames = [Image.open(BytesIO(b64decode(png))).convert("RGBA") for png in rendered["icons"]]
    ico = encode_ico(frames)
    tray = encode_ico([
        *tray_pixel_frames(),
        *(Image.open(BytesIO(b64decode(png))).convert("RGBA") for png in rendered["tray"]),
    ])

    if SOURCE.read_bytes() != source:
        raise RuntimeError("同步期间品牌 SVG 已更新，请重新同步")

    (WEB / "avatar.svg").write_bytes(source)
    (WEB / "avatar.png").write_bytes(b64decode(rendered["web"]))
    (ROOT / "src/setup/brand-avatar.png").write_bytes(b64decode(rendered["setup"]))
    (ROOT / "assets/pudding.ico").write_bytes(ico)
    (ROOT / "assets/pudding-setup.ico").write_bytes(ico)
    (ROOT / "assets/pudding-tray.ico").write_bytes(tray)
    (ROOT / "packages/ui-android/src/main/res/drawable/ic_pudding.xml").write_bytes(android)
    print("已从 avatar.svg 同步 Web、Windows 与 Android 图标")


if __name__ == "__main__":
    main()
