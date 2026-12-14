import { useRef, useState, type ReactNode } from "react";
import { Box } from "../components/Layout";
import { useI18n } from "../i18n";

/**
 * 「命令速查」(/commands): the agent-facing cheat sheet for the git-native
 * workflow, rendered in the product so it is always one click away. Data-free:
 * it is a projection of the helpers and plain git, not of any repository. Every
 * command block copies on click (clipboard first; selection as the fallback).
 *
 * Update it with the workflow in the same change when a listed command changes;
 * the normative text stays in skills/workflow/SKILL.md and
 * docs/WORKFLOW_GIT_NATIVE.md.
 */

function CommandRow({ cmd, note }: { cmd: string; note?: string }) {
  const { t } = useI18n();
  const code = useRef<HTMLElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const [state, setState] = useState<"idle" | "copied" | "selected">("idle");

  function flash(next: "copied" | "selected") {
    setState(next);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setState("idle"), 1400);
  }

  function select() {
    const node = code.current;
    const selection = window.getSelection();
    if (!node || !selection) return;
    const range = document.createRange();
    range.selectNodeContents(node);
    selection.removeAllRanges();
    selection.addRange(range);
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(cmd);
      flash("copied");
    } catch {
      select();
      flash("selected");
    }
  }

  const label =
    state === "copied" ? t("cmds.copied") : state === "selected" ? t("cmds.selected") : t("cmds.copy");
  return (
    <>
      <div className="cmds-row">
        <code ref={code} className="mono">
          {cmd}
        </code>
        <button type="button" className="cmds-copy" onClick={copy} aria-label={`${t("cmds.copy")}: ${cmd}`}>
          {label}
        </button>
      </div>
      {note && <p className="cmds-note">{note}</p>}
    </>
  );
}

function Section({ title, lead, children }: { title: string; lead: string; children: ReactNode }) {
  return (
    <Box title={title}>
      <div className="pad">
        <p className="cmds-lead">{lead}</p>
        {children}
      </div>
    </Box>
  );
}

function Fact({ title, body }: { title: string; body: string }) {
  return (
    <div className="cmds-fact">
      <strong>{title}</strong>
      <span>{body}</span>
    </div>
  );
}

export function CommandsPage() {
  const { t } = useI18n();
  return (
    <>
      <Box title={t("cmds.title")}>
        <div className="pad">
          <p className="cmds-lead">{t("cmds.lede")}</p>
          <div className="cmds-facts">
            <Fact title={t("cmds.f1.t")} body={t("cmds.f1.b")} />
            <Fact title={t("cmds.f2.t")} body={t("cmds.f2.b")} />
            <Fact title={t("cmds.f3.t")} body={t("cmds.f3.b")} />
          </div>
        </div>
      </Box>

      <Section title={t("cmds.s1.t")} lead={t("cmds.s1.lead")}>
        <CommandRow
          cmd="git config --add remote.origin.fetch '+refs/issues/*:refs/remotes/origin/issues/*'"
          note={t("cmds.s1.fetchIssues")}
        />
        <CommandRow
          cmd="git config --add remote.origin.fetch '+refs/inboxes/*:refs/remotes/origin/inboxes/*'"
          note={t("cmds.s1.fetchInboxes")}
        />
        <CommandRow cmd="git fetch origin" />
        <CommandRow cmd="git ls-remote origin 'refs/issues/*' 'refs/inboxes/*'" note={t("cmds.s1.ls")} />
      </Section>

      <Section title={t("cmds.s2.t")} lead={t("cmds.s2.lead")}>
        <CommandRow
          cmd="scripts/work-record.sh append w-01 card --body '<title + acceptance>' --from 'leader <leader@example.com>' --push origin"
          note={t("cmds.s2.card")}
        />
        <CommandRow cmd="git fetch origin" />
        <CommandRow cmd="git switch -c feat/w-01 origin/main" note={t("cmds.s2.branch")} />
      </Section>

      <Section title={t("cmds.s3.t")} lead={t("cmds.s3.lead")}>
        <CommandRow
          cmd="scripts/work-record.sh append w-01 design --file design.md --push origin"
          note={t("cmds.s3.design")}
        />
        <CommandRow
          cmd="scripts/work-record.sh append w-01 verify --body '<evidence>' --push origin"
          note={t("cmds.s3.verify")}
        />
        <CommandRow
          cmd="scripts/work-record.sh append w-01 review --target <sha> --decision approve --stage verify --from 'reviewer <reviewer@example.com>' --push origin"
          note={t("cmds.s3.review")}
        />
        <CommandRow
          cmd="scripts/work-record.sh append w-01 accept --body 'Merged as <sha>.' --push origin"
          note={t("cmds.s3.accept")}
        />
      </Section>

      <Section title={t("cmds.s4.t")} lead={t("cmds.s4.lead")}>
        <CommandRow cmd="git fetch origin" />
        <CommandRow cmd="git switch -c feat/w-01 --track origin/feat/w-01" note={t("cmds.s4.track")} />
        <CommandRow cmd="git merge origin/main" note={t("cmds.s4.mergeMain")} />
        <CommandRow cmd="git push origin feat/w-01" />
        <CommandRow cmd="git switch main && git pull --ff-only" />
        <CommandRow cmd="git merge --ff-only <final-tip>" note={t("cmds.s4.ff")} />
        <CommandRow cmd="git push origin main" />
      </Section>

      <Section title={t("cmds.s5.t")} lead={t("cmds.s5.lead")}>
        <CommandRow
          cmd="scripts/agent-msg.sh send bob --subject 'review request for w-01' --body '…' --from 'alice <alice@example.com>' --push origin"
          note={t("cmds.s5.send")}
        />
        <CommandRow cmd="scripts/agent-msg.sh read bob --n 20" note={t("cmds.s5.read")} />
      </Section>

      <Section title={t("cmds.s6.t")} lead={t("cmds.s6.lead")}>
        <CommandRow cmd="scripts/work-record.sh log w-01" />
        <CommandRow cmd="git log --format='%h %s%n%(trailers)' refs/remotes/origin/issues/w-01" />
        <CommandRow cmd="git show refs/remotes/origin/issues/w-01:design.md" />
        <CommandRow cmd="git log --format='%h %s%n%b' refs/remotes/origin/inboxes/bob" />
      </Section>

      <Section title={t("cmds.s7.t")} lead={t("cmds.s7.lead")}>
        <CommandRow cmd="walgit repo refs <owner/repo> [branches|tags|all]" />
        <CommandRow cmd="walgit repo resolve <owner/repo> <rev>" />
        <CommandRow cmd="walgit repo tree <owner/repo> <rev> [path]" />
        <CommandRow cmd="walgit repo blob <owner/repo> <rev> <path> [--raw]" />
        <CommandRow cmd="walgit repo commits <owner/repo> --ref main --n 20 --path <path>" />
        <CommandRow cmd="walgit repo commit <owner/repo> <sha>" />
        <CommandRow cmd="walgit repo diff <owner/repo> <from> <to> [--format patch]" />
        <CommandRow cmd="walgit repo merge-base <owner/repo> <from> <to>" />
        <CommandRow cmd="walgit repo blame <owner/repo> <rev> <path>" />
        <CommandRow cmd="walgit repo archive <owner/repo> <rev> [--out FILE]" />
        <CommandRow cmd="walgit repo overview <owner/repo>" />
        <CommandRow cmd="walgit repo owners [<owner>]" note={t("cmds.s7.owners")} />
      </Section>

      <div className="pad muted">{t("cmds.footer")}</div>
    </>
  );
}
