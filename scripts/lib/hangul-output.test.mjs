import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  HANGUL_OUTPUT_ROOTS,
  hangulOutputFindings,
  koreanTestTitles,
  scanHangulOutput,
} from "./hangul-output.mjs";

const repositoryRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);

function sinks(source, file) {
  return hangulOutputFindings(source, file).map(
    ({ line, sink }) => `${line} ${sink}`,
  );
}

describe("hangulOutputFindings in tooling source", () => {
  it("finds every Korean string, whichever helper prints it", () => {
    const source = [
      "const log = console.error;",
      'log("완료");',
      'const message = ["거부", detail].join("\\n");',
      "fail(`실패 ${code}`);",
      "// 주석은 출력이 아니다",
      "items.map((item) => `${item} 개`);",
    ].join("\n");
    expect(sinks(source, "scripts/lib/tool.mjs")).toEqual([
      "2 string in tooling source",
      "3 string in tooling source",
      "4 string in tooling source",
      "6 string in tooling source",
    ]);
    expect(sinks('const n: number = 1;\nconst label = "경고" as string;', "cli/lib/a.ts")).toEqual([
      "2 string in tooling source",
    ]);
  });

  it("reads multi-line help, nested fallbacks and URLs, not comments", () => {
    const source = [
      '// "주석"',
      "const help = `Usage:",
      "한국어 도움말 ${command}`;",
      'const error = `${cause || "오류"}`;',
      'const url = "https://example.test/한국어";',
    ].join("\n");
    expect(sinks(source, "cli/dure.mjs")).toEqual([
      "2 string in tooling source",
      "4 string in tooling source",
      "5 string in tooling source",
    ]);
  });

  it("finds Korean outside comments in shell, Python and PowerShell tools", () => {
    const shell = ["# 주석", 'prompt="한국어"', 'echo "ok" # 완료'].join("\n");
    expect(sinks(shell, "scripts/tool.sh")).toEqual(["2 string in tooling source"]);
    expect(sinks('"""한국어 설명"""\nprint("ok")  # 완료', "scripts/native/tool.py")).toEqual([
      "1 string in tooling source",
    ]);
    expect(sinks('$label = "한글"', "scripts/native/tool.ps1")).toEqual([
      "1 string in tooling source",
    ]);
  });
});

describe("hangulOutputFindings in tests and QA clients", () => {
  it("finds Korean in console output, stream writes and thrown errors", () => {
    const source = [
      'console.log("완료");',
      "console.error(`실패 ${count}건`);",
      'process.stderr.write(ok ? "" : "막힘\\n");',
      "options.stdout.write(`${total} 개`);",
      'throw new Error("버전 없음");',
      "throw `${path}: 없음`;",
    ].join("\n");
    expect(sinks(source, "scripts/example.test.mjs")).toEqual([
      "1 console output",
      "2 console output",
      "3 stream write",
      "4 stream write",
      "5 error text",
      "6 error text",
    ]);
  });

  it("finds Korean in test titles, through aliases too, and in assertion messages", () => {
    const source = [
      'test("한국어 제목", () => {});',
      'describe.skip("묶음", () => {});',
      'it.each([["a"]])("표 %s", () => {});',
      'assert.equal(actual, expected, "값이 다르다");',
      'assert.ok(ready, `준비 안 됨: ${name}`);',
      'assert(ready, "준비");',
      'assert.fail("실패");',
      'assert.throws(run, "던져야 한다");',
      'expect(value, "기대 메시지").toBe(1);',
      'const macosTest = it.skipIf(process.platform !== "darwin");',
      "const { fixtureTest } = concurrentTests(test, 2);",
      'macosTest("맥 전용", () => {});',
      'fixtureTest.each([[1]])("픽스처 %s", () => {});',
      'it.each`a ${1}`("태그 표", () => {});',
    ].join("\n");
    expect(sinks(source, "scripts/example.test.mjs")).toEqual([
      "1 test title",
      "2 test title",
      "3 test title",
      "4 assertion message",
      "5 assertion message",
      "6 assertion message",
      "7 assertion message",
      "8 assertion message",
      "9 assertion message",
      "12 test title",
      "13 test title",
      "14 test title",
    ]);
  });

  it("keeps Korean that a test sends or compares", () => {
    const source = [
      "// 주석은 출력이 아니다",
      "/* 블록 주석 */",
      'const input = "한글 👋";',
      'test.each([["한글", "한글"]])("round-trips %s", () => {});',
      'assert.equal(read(), "한글", "reads the payload back");',
      'assert.deepEqual(rows, ["한글"]);',
      "assert.match(output, /한글/);",
      "assert.throws(run, /한글/);",
      'assert.throws(run, new Error("한글"));',
      'expect(type("한글")).toBe("한글");',
      'expect(() => run()).toThrow(new Error("한글 오류"));',
      'vi.fn().mockRejectedValue(new Error("권한 없음"));',
      'console.log(rows.filter((row) => row.lang === "한국어").length);',
      'fs.writeFileSync(file, "한글");',
      'send({ text: "한글" });',
    ].join("\n");
    expect(sinks(source, "scripts/example.test.mjs")).toEqual([]);
    expect(sinks('const pasted = "한글 입력";\nconsole.log("완료");', "scripts/qa/client.mjs")).toEqual([
      "2 console output",
    ]);
  });

  it("finds Korean in shell output statements, not in their data or comments", () => {
    const shell = [
      "# 주석",
      'echo "완료"',
      '  printf "%s 건\\n" "$count" >&2',
      'prompt="한국어 입력"',
      'echo_prefix="한글"',
      'echo "done" # 완료 표시',
      'command -v jq >/dev/null || { echo "jq 없음" >&2; exit 2; }',
      'if [ -z "$x" ]; then fail "값 없음"; fi',
      "echo \\",
      '  "둘째 줄"',
      'Write-Host "완료"',
    ].join("\n");
    expect(sinks(shell, "scripts/qa/smoke.sh")).toEqual([
      "2 shell or Python output",
      "3 shell or Python output",
      "7 shell or Python output",
      "8 shell or Python output",
      "9 shell or Python output",
      "11 shell or Python output",
    ]);
  });

  it("finds Korean in Python output statements, also when they continue on the next line", () => {
    const python = [
      "# 주석",
      'print("완료")',
      "raise SystemExit(",
      '    f"실패: {code}")',
      'body = "내용"',
      'assert status == 202, f"응답 이상: {status}"',
      'print("done")  # 완료',
      'sys.exit("종료")',
      'sys.stderr.write("경고\\n")',
    ].join("\n");
    expect(sinks(python, "scripts/qa/check.py")).toEqual([
      "2 shell or Python output",
      "3 shell or Python output",
      "6 shell or Python output",
      "8 shell or Python output",
      "9 shell or Python output",
    ]);
  });
});

describe("hangulOutputFindings", () => {
  it("reads Korean written as escapes", () => {
    expect(sinks('export const label = "\\uD55C\\uAE00";', "scripts/x.mjs")).toEqual([
      "1 string in tooling source",
    ]);
    expect(sinks('it("\\u{D55C} title", () => {});', "scripts/x.test.mjs")).toEqual(["1 test title"]);
  });

  it("ignores files it does not read", () => {
    expect(sinks('console.log("완료");', "scripts/notes.md")).toEqual([]);
  });

  it("reports the Korean text it found, a template's pieces together", () => {
    expect(hangulOutputFindings("console.log(`범위 ${scope} 끝`);", "a.test.mjs")).toEqual([
      { file: "a.test.mjs", line: 1, sink: "console output", text: "범위  …  끝" },
    ]);
  });
});

describe("koreanTestTitles", () => {
  it("reads only the titles of a TypeScript or JSX test, not its other output", () => {
    const source = [
      'describe("화면", () => {',
      '  it("renders an English title", () => render(<Label text="한국어" />));',
      '  it("라벨", () => { console.log("출력"); expect(label(), "메시지").toBe("값"); });',
      "});",
    ].join("\n");
    for (const file of ["src/view.test.tsx", "src/view.test.jsx"]) {
      expect(koreanTestTitles(source, file).map(({ line }) => line)).toEqual([1, 3]);
    }
    expect(koreanTestTitles(source, "src/view.tsx")).toEqual([]);
  });
});

describe("scripts and cli print English", () => {
  it("has no Korean in tooling source, or in the output, errors, test titles or assertion messages of its tests", () => {
    const { files, findings } = scanHangulOutput(repositoryRoot);
    // A walk that silently finds nothing would pass, so hold a floor.
    expect(files).toBeGreaterThan(500);
    expect(
      findings.map(({ file, line, sink, text }) => `${file}:${line} ${sink}: ${text}`),
      [
        `Contributors read ${HANGUL_OUTPUT_ROOTS.map((root) => `${root}/`).join(" and ")} when a check fails, so it is in English.`,
        "Tooling source holds no Korean string. Tests and QA clients may send and compare Korean,",
        "but their output, thrown errors, test titles and assertion messages are English.",
        "Translate the lines below. See Code design in CONTRIBUTING.md.",
      ].join(" "),
    ).toEqual([]);
  });
});
