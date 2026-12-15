import { describe, expect, it, vi } from "vitest";
import dureSourcePlugin, {
  SOURCE_ATTRIBUTE,
  shouldAnnotate,
  sourceLabel,
} from "./babel-dure-source.mjs";

const ROOT = "/repo";

describe("sourceLabel", () => {
  it("builds the repository-relative path and the line number", () => {
    expect(sourceLabel("/repo/src/components/Foo.tsx", 42, ROOT)).toBe(
      "src/components/Foo.tsx:42",
    );
  });

  // 사용자 홈 경로를 에이전트 프롬프트에 흘리지 않는다.
  it("keeps only the file name of a file outside the repository", () => {
    expect(sourceLabel("/Users/someone/other/Bar.tsx", 7, ROOT)).toBe("Bar.tsx:7");
  });

  it("gives only the path without a line number", () => {
    expect(sourceLabel("/repo/src/a.tsx", undefined, ROOT)).toBe("src/a.tsx");
  });

  it("builds nothing without a file name", () => {
    expect(sourceLabel(undefined, 1, ROOT)).toBeUndefined();
  });

  it("normalizes Windows separators too", () => {
    expect(sourceLabel("C:\\repo\\src\\a.tsx", 3, "C:\\repo")).toBe("src/a.tsx:3");
  });
});

describe("shouldAnnotate", () => {
  it("tags only lowercase DOM elements", () => {
    expect(shouldAnnotate("div", [])).toBe(true);
    expect(shouldAnnotate("my-element", [])).toBe(true);
  });

  // 컴포넌트에 넣으면 DOM에 닿지 않는 채 prop으로 흘러가 계약만 오염된다.
  it("does not tag components", () => {
    expect(shouldAnnotate("Button", [])).toBe(false);
    expect(shouldAnnotate("Foo", [])).toBe(false);
  });

  it("a value written by hand wins", () => {
    expect(shouldAnnotate("div", [SOURCE_ATTRIBUTE])).toBe(false);
  });

  it("does not tag an element whose name is not a string", () => {
    expect(shouldAnnotate(undefined, [])).toBe(false);
  });
});

/** babel 없이 visitor를 직접 돌린다 — @babel/core는 직접 의존성이 아니다.
 *  실제 파이프라인에서의 동작은 headless DOM 검증으로 확인한다. */
function runVisitor(node, filename) {
  const types = {
    jsxAttribute: (name, value) => ({ type: "JSXAttribute", name, value }),
    jsxIdentifier: (name) => ({ type: "JSXIdentifier", name }),
    stringLiteral: (value) => ({ type: "StringLiteral", value }),
  };
  const plugin = dureSourcePlugin({ types }, { root: ROOT });
  plugin.visitor.JSXOpeningElement({ node }, { filename });
  return node.attributes;
}

const opening = (tag, attributes = [], line = 12) => ({
  name: { type: "JSXIdentifier", name: tag },
  attributes,
  loc: { start: { line } },
});

describe("dureSourcePlugin visitor", () => {
  it("puts the source attribute first on a DOM element", () => {
    const attributes = runVisitor(opening("div"), "/repo/src/a.tsx");
    expect(attributes).toHaveLength(1);
    expect(attributes[0].name.name).toBe(SOURCE_ATTRIBUTE);
    expect(attributes[0].value.value).toBe("src/a.tsx:12");
  });

  // 뒤에 오는 spread나 명시적 속성이 이겨야 하므로 맨 앞이다.
  it("puts it before the existing attributes", () => {
    const existing = { type: "JSXAttribute", name: { name: "className" } };
    const attributes = runVisitor(opening("div", [existing]), "/repo/src/a.tsx");
    expect(attributes[0].name.name).toBe(SOURCE_ATTRIBUTE);
    expect(attributes[1]).toBe(existing);
  });

  it("leaves components alone", () => {
    expect(runVisitor(opening("Button"), "/repo/src/a.tsx")).toHaveLength(0);
  });

  it("leaves a JSXMemberExpression (<Foo.Bar>) alone", () => {
    const node = {
      name: { type: "JSXMemberExpression" },
      attributes: [],
      loc: { start: { line: 3 } },
    };
    expect(runVisitor(node, "/repo/src/a.tsx")).toHaveLength(0);
  });

  it("adds nothing when the file name is unknown", () => {
    expect(runVisitor(opening("div"), undefined)).toHaveLength(0);
  });

  it("adds it to an element that has only a spread", () => {
    const spread = { type: "JSXSpreadAttribute" };
    const attributes = runVisitor(opening("div", [spread]), "/repo/src/a.tsx");
    expect(attributes).toHaveLength(2);
    expect(attributes[0].name.name).toBe(SOURCE_ATTRIBUTE);
  });
});
