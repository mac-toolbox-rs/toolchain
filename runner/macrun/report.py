"""The suite's reports: results.json, JUnit XML, and a Markdown summary (for GitHub's step summary)."""
import json
import xml.sax.saxutils as sx
from pathlib import Path

FAILING = ("FAIL", "TIMEOUT", "NOSTART", "INFRA")


def label(r):
    """The verdict with its qualifiers: (allowed) for an allowed failure, (expected to fail) for a
    row with allow_failure that passed (its allow_failure may be stale), (flaky) for a pass on a
    retry after a failure that was not the infrastructure's."""
    text = r.verdict
    if r.allowed and r.verdict in FAILING:
        text += " (allowed)"
    elif r.allowed and r.verdict == "PASS":
        text += " (expected to fail)"
    if r.flaky:
        text += " (flaky)"
    return text


def counts(results):
    c = {}
    for r in results:
        key = label(r).replace(" (flaky)", "")
        c[key] = c.get(key, 0) + 1
    return c


def write_json(results, path, meta):
    Path(path).write_text(json.dumps({"meta": meta, "results": [r.to_json() for r in results]}, indent=1))


def write_junit(results, path, suite_name):
    cases = []
    fails = errors = skips = 0
    for r in results:
        name = sx.quoteattr(r.name)
        body = ""
        if r.verdict == "SKIP":
            skips += 1
            body = f"<skipped message={sx.quoteattr(r.detail)}/>"
        elif r.verdict in FAILING and not r.allowed:
            tag = "error" if r.verdict == "INFRA" else "failure"
            errors += tag == "error"
            fails += tag == "failure"
            text = sx.escape(f"{r.detail}\n--- stdout\n{r.stdout}\n--- stderr\n{r.stderr}")
            body = f"<{tag} message={sx.quoteattr(r.verdict + ': ' + r.detail)}>{text}</{tag}>"
        cases.append(f'  <testcase classname="{sx.escape(r.machine)}" name={name} time="{r.wall}">{body}</testcase>')
    Path(path).write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        f'<testsuite name={sx.quoteattr(suite_name)} tests="{len(results)}" failures="{fails}" errors="{errors}" '
        f'skipped="{skips}">\n' + "\n".join(cases) + "\n</testsuite>\n")


def markdown(results, title, wall=None):
    c = counts(results)
    lines = [f"### {title}", "", ", ".join(f"{k}: {v}" for k, v in sorted(c.items()))
             + (f"; wall {wall:.0f} s" if wall else ""), "",
             "| Row | Machine | Verdict | Time (s) | Detail |", "|---|---|---|---|---|"]
    order = {"FAIL": 0, "TIMEOUT": 0, "NOSTART": 0, "INFRA": 1, "PASS": 3, "SKIP": 4}

    def rank(r):
        if r.verdict == "PASS" and (r.allowed or r.flaky):
            return 2                 # worth a look: a stale allow_failure, or a retry
        return order.get(r.verdict, 2) + (2 if r.allowed else 0)
    for r in sorted(results, key=lambda r: (rank(r), r.name)):
        verdict = label(r)
        detail = r.detail.replace("|", "\\|").replace("\n", " ")[:160]
        lines.append(f"| {r.name} | {r.machine} | {verdict} | {r.wall} | {detail} |")
    return "\n".join(lines) + "\n"


def merge(paths):
    """Results of several results.json files (one per shard), for the report job."""
    from .run import Result
    out = []
    for path in paths:
        for item in json.loads(Path(path).read_text())["results"]:
            out.append(Result(**item))
    return out
