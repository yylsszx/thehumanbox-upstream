#!/usr/bin/env python3
"""Rebase-sync the thehumanbox-upstream mirror onto 1homsi/thehumanbox.

Layout produced by this script:

    main     = upstream/main tip + our overlay
               (one commit: "chore: sync upstream <ts> — rebase ...")
    upstream = a pure mirror ref at upstream/main's tip

Why a rebase and not a merge: upstream rewrites history from time to time
(release automation), so merges eventually conflict; replaying our overlay
onto whatever their tip is never does.

Why the Git Data API and not git push: the fork is synced with a token whose
backing GitHub App may have no `workflows` permission, and GitHub rejects
any git push that carries .github/workflows changes. The API path has no
such rejection.

THE OVERLAY IS A TREE DIFF, NOT A COMMIT-DIFF. The overlay is every path
where our main's tree differs from the upstream tree our main was last
built on. That base is recorded, not derived from main's commit shape —
priority:

  1. the `base_tree: <sha>` line in the .last-sync blob on main (written by
     this script and by hand pushes that follow the same convention),
  2. the tree of our `upstream` mirror branch (kept at the base tip by this
     script and by those pushes),
  3. (legacy fallback, with a loud warning) the tree of main's first
     parent.

Deriving the base from the commit shape was the 2026-12-20 bug: a hand push
had stacked TWO commits on main (machinery, then gameplay), so the parent of
main was our own reset commit, the "overlay" diffed against it came out as
only the gameplay files, and the daily rebase silently deleted the sync
machinery — after which no further sync could run. A recorded base (and the
canary below) make that class of failure impossible regardless of how many
commits a push stacks.

Canary: if our main's tree carries scripts/sync_upstream.py, the overlay
must carry it too (upstream never has that file). A sync that would drop
its own machinery aborts instead.

Reads GH_TOKEN (required) and GITHUB_REPOSITORY (optional override).
Prints "upstream-moved: yes|no" as the last line for the workflow to act on.
"""
import json
import os
import re
import sys
import urllib.error
import urllib.request
from datetime import datetime, timezone

UPSTREAM = "1homsi/thehumanbox"
REPO = os.environ.get("GITHUB_REPOSITORY", "yylsszx/thehumanbox-upstream")
TOKEN = os.environ["GH_TOKEN"]

# Upstream files that must NOT exist on the mirror (sha: null deletes a
# path from the base tree): dependabot would open PRs here that the daily
# rebase would immediately wipe, since only the overlay paths survive.
DELETIONS = [".github/dependabot.yml"]

CANARY = "scripts/sync_upstream.py"


def api(method, repo, path, body=None):
    req = urllib.request.Request(
        f"https://api.github.com/repos/{repo}/{path}",
        method=method,
        headers={
            "Authorization": f"Bearer {TOKEN}",
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
        },
        data=json.dumps(body).encode() if body is not None else None,
    )
    try:
        with urllib.request.urlopen(req) as r:
            text = r.read()
            return r.status, json.loads(text) if text else {}
    except urllib.error.HTTPError as e:
        try:
            return e.code, json.loads(e.read() or b"{}")
        except Exception:
            return e.code, {}


def must(status, resp, what):
    if status not in (200, 201, 204):
        print(f"::error::{what} failed: HTTP {status} {json.dumps(resp)[:400]}")
        sys.exit(1)


def tree_of(repo, commit_sha, what):
    status, c = api("GET", repo, f"git/commits/{commit_sha}")
    must(status, c, f"reading {what} commit")
    return c["tree"]["sha"]


def flat_tree(repo, tree_sha, what):
    status, t = api("GET", repo, f"git/trees/{tree_sha}?recursive=1")
    must(status, t, f"listing {what} tree")
    if t.get("truncated"):
        print(f"::error::{what} tree listing truncated; overlay scan needs a wider strategy")
        sys.exit(1)
    blobs = {}
    for e in t.get("tree", []):
        if e.get("type") == "blob":
            blobs[e["path"]] = (e["sha"], e["mode"])
    return blobs


def blob_of(repo, path):
    status, blob = api("GET", repo, f"contents/{path}")
    if status != 200:
        return None
    import base64
    return base64.b64decode(blob["content"]).decode("utf-8", "replace")


def main():
    # 1. Upstream tip + tree.
    status, ref = api("GET", UPSTREAM, "git/ref/heads/main")
    must(status, ref, "reading upstream main")
    up_tip = ref["object"]["sha"]
    up_tree = tree_of(UPSTREAM, up_tip, "upstream tip")
    up_blobs = flat_tree(UPSTREAM, up_tree, "upstream")

    # 2. Our current main.
    status, ref = api("GET", REPO, "git/ref/heads/main")
    must(status, ref, "reading our main")
    our_tip = ref["object"]["sha"]
    our_tree = tree_of(REPO, our_tip, "our main")
    our_blobs = flat_tree(REPO, our_tree, "our main")

    # 3. The recorded base, in priority order.
    base_tree = None
    base_source = None
    last_sync = blob_of(REPO, ".last-sync")
    if last_sync:
        m = re.search(r"^base_tree: ([0-9a-f]{40})$", last_sync, re.M)
        if m:
            base_tree = m.group(1)
            base_source = ".last-sync"
    if base_tree is None:
        status, r = api("GET", REPO, "git/ref/heads/upstream")
        if status == 200:
            mirror_tree = tree_of(REPO, r["object"]["sha"], "mirror branch")
            base_tree = mirror_tree
            base_source = "upstream branch"
    if base_tree is None:
        status, c = api("GET", REPO, f"git/commits/{our_tip}")
        must(status, c, "reading our main commit")
        if c.get("parents"):
            base_tree = tree_of(REPO, c["parents"][0]["sha"], "main parent")
            base_source = "main parent (LEGACY — record a base_tree!)"
            print("::warning::no recorded base_tree; using main's parent tree. "
                  "A multi-commit push before this run can lose overlay files.")
    if base_tree is None:
        print("::error::no base tree could be determined; refusing to sync blindly")
        sys.exit(1)
    base_blobs = flat_tree(REPO, base_tree, f"recorded base ({base_source})")

    print(f"upstream tip: {up_tip[:10]} (tree {up_tree[:10]})")
    print(f"our main:     {our_tip[:10]} (tree {our_tree[:10]})")
    print(f"base tree:    {base_tree[:10]} (from {base_source})")

    # 4. Overlay = every path where our main differs from the base tree.
    entries = []
    clobbered = []
    for path, (sha, mode) in sorted(our_blobs.items()):
        base = base_blobs.get(path)
        if base is not None and base[0] == sha:
            continue  # unchanged since the last sync: not ours
        entries.append({"path": path, "mode": mode, "type": "blob", "sha": sha})
        up = up_blobs.get(path)
        if up is not None and up[0] != sha:
            clobbered.append(path)
    for path in sorted(set(base_blobs) - set(our_blobs)):
        # Ours deleted an upstream file; only meaningful if the path is on
        # the new upstream tip too (a null sha deletes from the base tree).
        if path in up_blobs:
            entries.append({"path": path, "mode": "100644", "type": "blob", "sha": None})
    for path in DELETIONS:
        if path in up_blobs and path not in our_blobs:
            entry = {"path": path, "mode": "100644", "type": "blob", "sha": None}
            if entry not in entries:
                entries.append(entry)
    print(f"overlay: {len(entries)} files"
          + (f" (upstream also changed {len(clobbered)} of them: "
             f"{', '.join(clobbered[:8])}" + (" ..." if len(clobbered) > 8 else "")
             if clobbered else ""))
    for path in clobbered:
        print(f"::warning::overlay path {path} was also changed upstream; keeping ours")

    # 5. The canary: a sync that would drop its own machinery aborts.
    if CANARY in our_blobs and not any(e["path"] == CANARY for e in entries):
        print(f"::error::the overlay computation dropped {CANARY}, which our main "
              "carries — this sync would delete the sync machinery itself. "
              "The recorded base tree is wrong (stale .last-sync or mirror branch); "
              "fix the base before running again.")
        sys.exit(1)

    # 6. A fresh heartbeat blob, recording the base this run builds on.
    ts = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    heartbeat = f"{ts}\nbase_tree: {up_tree}\n"
    status, blob = api("POST", REPO, "git/blobs", {"content": heartbeat, "encoding": "utf-8"})
    must(status, blob, "creating heartbeat blob")
    entries.append({"path": ".last-sync", "mode": "100644", "type": "blob", "sha": blob["sha"]})

    # 7. Tree = upstream's tree + our overlay.
    status, new_tree = api("POST", REPO, "git/trees", {"base_tree": up_tree, "tree": entries})
    must(status, new_tree, "creating overlay tree on upstream")

    # 8. Commit on top of the upstream tip.
    status, new_commit = api(
        "POST",
        REPO,
        "git/commits",
        {
            "message": f"chore: sync upstream {ts} — rebase our overlay onto {up_tip[:10]}",
            "tree": new_tree["sha"],
            "parents": [up_tip],
        },
    )
    must(status, new_commit, "creating sync commit")

    # 9. Move main (force: history is rewritten by design).
    status, r = api("PATCH", REPO, "git/refs/heads/main", {"sha": new_commit["sha"], "force": True})
    must(status, r, "updating main")
    print(f"main -> {new_commit['sha'][:10]}")

    # 10. Pure mirror branch at the upstream tip.
    status, r = api("PATCH", REPO, "git/refs/heads/upstream", {"sha": up_tip, "force": True})
    if status == 422:  # branch missing — create it
        status, r = api("POST", REPO, "git/refs", {"ref": "refs/heads/upstream", "sha": up_tip})
    must(status, r, "updating the upstream mirror branch")
    print(f"upstream branch -> {up_tip[:10]}")

    print(f"upstream-moved: {'yes' if base_tree != up_tree else 'no'}")


if __name__ == "__main__":
    main()
