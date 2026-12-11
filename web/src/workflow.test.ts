import { describe, expect, it } from "vitest";
import type { Commit } from "./api";
import {
  capText,
  commitChips,
  deriveIssue,
  eventOf,
  filterIssues,
  messageOf,
  noteCommand,
  noteExcerpt,
  parseSubject,
  sortIssuesNewestFirst,
  trailerOf,
} from "./workflow";

let n = 0;
function c(partial: Partial<Commit>): Commit {
  n += 1;
  const sha = partial.sha ?? ` SHA-${n.toString().padStart(7, "0")}`.trim();
  return {
    sha,
    parents: partial.parents ?? [],
    author: partial.author ?? "alice",
    author_email: partial.author_email ?? "alice@example.invalid",
    author_date: partial.author_date ?? "2026-12-11T10:00:00Z",
    committer: partial.committer ?? partial.author ?? "alice",
    commit_date: partial.commit_date ?? partial.author_date ?? "2026-12-11T10:00:00Z",
    subject: partial.subject ?? "plain: subject",
    body: partial.body ?? "",
    trailers: partial.trailers ?? [],
  };
}

const t = (key: string, value: string) => ({ key, value });

describe("parseSubject", () => {
  it("names the typed event kinds", () => {
    expect(parseSubject("design(w-01): release manifest")).toEqual({ kind: "design", id: "w-01", rest: "release manifest" });
    expect(parseSubject("implement(w-01): pin the manifest").kind).toBe("implement");
    expect(parseSubject("review(w-01): approve design").kind).toBe("review");
    expect(parseSubject("ci(w-01): release gates").kind).toBe("ci");
    expect(parseSubject("merge_result(w-01): fast-forward").kind).toBe("merge_result");
  });
  it("leaves plain commits alone", () => {
    expect(parseSubject("fix(export): escape CSV")).toEqual({ kind: "plain", id: null, rest: "fix(export): escape CSV" });
    expect(parseSubject("merge: integrate w-01").kind).toBe("plain");
  });
});

describe("trailerOf", () => {
  it("is case-insensitive on the key", () => {
    const e = eventOf(c({ trailers: [t("Decision", "approve")] }));
    expect(trailerOf(e, "decision")).toBe("approve");
    expect(trailerOf(e, "Decision")).toBe("approve");
    expect(trailerOf(e, "Missing")).toBeUndefined();
  });
});

describe("deriveIssue", () => {
  const tip = "c".repeat(40);
  const codeTip = tip;

  it("is merged when a merge_result exists, whatever came later", () => {
    const commits = [
      c({ subject: "design(w-01): x", trailers: [t("Stage", "design")] }),
      c({ subject: "merge_result(w-01): ff", trailers: [t("Commit", tip), t("Main", tip), t("Mode", "ff-only")] }),
    ];
    const d = deriveIssue("w-01", commits, false, { codeTip });
    expect(d.merged).toBe(true);
    expect(d.decision.state).toBe("confirmed");
  });

  it("falls back to the latest review verdict, then awaiting", () => {
    const review = [
      c({ subject: "review(w-01): approve design", trailers: [t("Decision", "approve"), t("Reviewer", "bob")] }),
    ];
    expect(deriveIssue("w-01", review, false).decision).toEqual({ state: "advice", review: expect.anything(), verdict: "approve" });
    const design = [c({ subject: "design(w-01): x", trailers: [t("Stage", "design")] })];
    expect(deriveIssue("w-01", design, false).decision.state).toBe("awaiting");
  });

  it("marks advice whose Review-Of is not the current code tip", () => {
    const review = c({
      subject: "review(w-01): approve",
      trailers: [t("Decision", "approve"), t("Review-Of", "a".repeat(40))],
    });
    const stale = deriveIssue("w-01", [review], false, { codeTip });
    expect(stale.review?.onCurrentTip).toBe(false);
    const current = deriveIssue("w-01", [c({ subject: "review(w-01): approve", trailers: [t("Decision", "approve"), t("Review-Of", tip)] })], false, { codeTip });
    expect(current.review?.onCurrentTip).toBe(true);
    // docs-only item: nothing to compare against
    expect(deriveIssue("w-09", [c({ subject: "review(w-09): approve", trailers: [t("Decision", "approve"), t("Review-Of", "a".repeat(40))] })], false).review?.onCurrentTip).toBeNull();
  });

  it("marks CI onFinalTip only on the merged/branch tip", () => {
    const mk = (bound: string) => [
      c({ subject: "merge_result(w-01): ff", trailers: [t("Commit", tip)] }),
      c({ subject: "ci(w-01): gates", trailers: [t("Commit", bound), t("Conclusion", "success"), t("Runner", "runner-a")] }),
    ];
    const on = deriveIssue("w-01", mk(tip), false, { codeTip });
    expect(on.ci?.onFinalTip).toBe(true);
    const off = deriveIssue("w-01", mk("a".repeat(40)), false, { codeTip });
    expect(off.ci?.onFinalTip).toBe(false);
    expect(off.ci?.conclusion).toBe("success");
    expect(off.ci?.runner).toBe("runner-a");
  });

  it("titles from the seed (oldest) event when the page is whole", () => {
    const commits = [
      c({ subject: "ci(w-01): gates" }),
      c({ subject: "design(w-01): release manifest" }),
    ];
    expect(deriveIssue("w-01", commits, false).title).toBe("release manifest");
    // With more pages the oldest is unknown: fall back to the newest typed subject.
    expect(deriveIssue("w-01", commits, true).title).toBe("gates");
  });

  it("sees the code branch only when it exists", () => {
    const d = deriveIssue("w-09", [c({ subject: "design(w-09): x" })], false);
    expect(d.codeBranch).toBeNull();
    expect(deriveIssue("w-01", [c({ subject: "design(w-01): x" })], false, { codeTip }).codeBranch).toBe("feat/w-01");
  });

  it("sorts newest first and filters by title/id/author", () => {
    const rows = [
      deriveIssue("w-a", [c({ subject: "design(w-a): old", author_date: "2026-12-10T10:00:00Z" })], false),
      deriveIssue("w-b", [c({ subject: "design(w-b): new", author_date: "2026-12-11T10:00:00Z" })], false),
    ];
    expect(sortIssuesNewestFirst(rows).map((r) => r.id)).toEqual(["w-b", "w-a"]);
    expect(filterIssues(rows, "new").map((r) => r.id)).toEqual(["w-b"]);
    expect(filterIssues(rows, "W-A").map((r) => r.id)).toEqual(["w-a"]);
    expect(filterIssues(rows, "  ")).toHaveLength(2);
  });
});

describe("messageOf", () => {
  it("reads the envelope from trailers and the text from the body", () => {
    const m = messageOf(
      c({
        subject: "message: review request",
        body: "Please review the final tip.",
        trailers: [t("From", "alice <a@x>"), t("To", "bob <b@x>"), t("Message-ID", "w-01-review-1"), t("Reply-To", "w-01-design-2")],
      }),
    );
    expect(m.from).toBe("alice <a@x>");
    expect(m.to).toBe("bob <b@x>");
    expect(m.messageId).toBe("w-01-review-1");
    expect(m.replyTo).toBe("w-01-design-2");
    expect(m.body).toBe("Please review the final tip.");
  });
  it("tolerates a missing envelope", () => {
    const m = messageOf(c({ subject: "hello", body: "hi" }));
    expect(m.from).toBeNull();
    expect(m.replyTo).toBeNull();
    expect(m.body).toBe("hi");
  });
});

describe("commitChips", () => {
  it("chips the typed kind and verdicts", () => {
    expect(commitChips(c({ subject: "ci(w-01): gates", trailers: [t("Conclusion", "success")] }))).toEqual([
      { label: "ci", tone: "plain" },
      { label: "success", tone: "ok" },
    ]);
    expect(commitChips(c({ subject: "review(w-01): request changes", trailers: [t("Decision", "request-changes")] }))).toEqual([
      { label: "review", tone: "plain" },
      { label: "request-changes", tone: "warn" },
    ]);
  });
  it("chips merges by parents", () => {
    expect(commitChips(c({ subject: "merge: integrate", parents: ["x", "y"] }))).toEqual([{ label: "merge", tone: "merge" }]);
    expect(commitChips(c({ subject: "plain work" }))).toEqual([]);
  });
});

describe("notes helpers", () => {
  it("formats the git notes command per ref", () => {
    expect(noteCommand("refs/notes/review", "4c9e0aafull")).toBe("git notes --ref=review show 4c9e0aa");
    expect(noteCommand("refs/notes/commits", "4c9e0aafull")).toBe("git notes show 4c9e0aa");
    expect(noteCommand("refs/notes/commits", "4c9e0a")).toBe("git notes show 4c9e0a");
  });
  it("caps an untrusted body", () => {
    expect(capText("short")).toBe("short");
    expect(capText("x".repeat(5000), 100)).toHaveLength(102);
    expect(capText("x".repeat(5000), 100).endsWith("…")).toBe(true);
  });
  it("excerpts the first non-empty line", () => {
    expect(noteExcerpt("  first line\nsecond\n")).toBe("first line");
    expect(noteExcerpt("x".repeat(200))).toHaveLength(120);
    expect(noteExcerpt("x".repeat(200)).endsWith("…")).toBe(true);
  });
});
