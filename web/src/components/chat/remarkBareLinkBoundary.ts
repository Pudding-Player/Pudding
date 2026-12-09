import type { Link, Parent, Root } from "mdast";

const prosePunctuation = /[，。！？；：、]/u;
const cjkLetter =
  /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u;
const addressContinuation = /[/#?&=%]|\.[a-z0-9]/i;

function proseStart(label: string) {
  const punctuation = label.search(prosePunctuation);
  const end = punctuation < 0 ? label.length : punctuation;
  const address = label.slice(0, end);
  const letter = address.search(cjkLetter);
  // 独立的中文路径段、查询值和带扩展名的文件名可以是地址本身。
  if (
    letter > 0 &&
    /[a-z0-9)\]]$/i.test(address.slice(0, letter)) &&
    !addressContinuation.test(address.slice(letter))
  ) {
    return letter;
  }

  // 句号也可以充当国际化域名的分隔点。
  if (
    label[end] === "。" &&
    /^[a-z0-9-]+(?:[./:?#]|$)/i.test(label.slice(end + 1)) &&
    /^(?:https?:\/\/|www\.)[^/?#]+$/i.test(label.slice(0, end))
  ) {
    return label.length;
  }
  return end;
}

function detachProse(link: Link, source: string) {
  const offset = link.position?.start.offset;
  if (
    offset !== undefined &&
    (source[offset] === "[" || source[offset] === "<")
  ) {
    return;
  }
  const label = link.children[0];
  if (link.children.length !== 1 || label?.type !== "text") return;
  const value = label.value;
  const prefix = /^www\./i.test(value) ? "http://" : "";
  if (!/^(?:https?:\/\/|www\.)/i.test(value) || link.url !== prefix + value) {
    return;
  }

  const end = proseStart(value);
  if (end === value.length) return;
  const shortened = value.slice(0, end);
  const url = prefix + shortened;
  if (!URL.canParse(url)) return;

  label.value = shortened;
  link.url = url;
  return value.slice(end);
}

/** 将 GFM 裸链接误收的中文正文恢复为相邻文本节点。 */
export function remarkBareLinkBoundary() {
  return (tree: Root, file: { toString(): string }) => {
    const source = file.toString();
    const visit = (parent: Parent) => {
      for (const [index, child] of parent.children.entries()) {
        if (child.type === "link") {
          const prose = detachProse(child, source);
          if (prose) {
            parent.children.splice(index + 1, 0, {
              type: "text",
              value: prose,
            });
          }
        } else if ("children" in child) {
          visit(child as Parent);
        }
      }
    };
    visit(tree);
  };
}
