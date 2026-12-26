"""Fills the former server with made-up data, remembers every answer, and compares the new server's answers with it,
byte for byte. old-and-new.sh runs it."""
import base64
import concurrent.futures as pool
import hashlib
import io
import json
import sys
import zipfile

from check import COPIES, WEBSITE, WORK, YAML, ask, good, key, passed, sign_in

OLD = "copy-1"
LONG = "Zeile mit ä, 漢字, 👩‍👩‍👧 und e\u0301.\n" * 5000


def zipped(name, extra):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for path, text in {name: extra, "readme/ä.md": LONG}.items():
            z.writestr(zipfile.ZipInfo(path, (2026, 1, 2, 3, 4, 6)), text)
    return base64.b64encode(out.getvalue()).decode()


def fill():
    people = {name: sign_in(OLD, name) for name in ("alice", "bob", "carol")}
    bundles = [(p.read_bytes(), p.with_suffix(".commit").read_text().strip()) for p in sorted(WORK.glob("*.bundle"))]
    names = []
    for n in range(14):
        owner = people[["alice", "bob", "carol"][n % 3]]
        name = f"s.sample-{n}"
        body = {"id": name, "name": ["", "Näme 🌱", LONG[:3000]][n % 3], "description": ["", "x", LONG][n % 3], "yaml": YAML + "# " + LONG[: n * 900].replace("\n", " "),
                "visibility": "private" if n % 5 == 4 else "public", "tags": [[], ["a"], ["ü", "", "🎈"]][n % 3]}
        good(OLD, "POST", "/api/v1/starters", body, owner)
        names.append(name)
        if n % 4 == 3:
            continue  # a draft without a bundle
        for number, (bundle, commit) in enumerate(bundles if n % 2 else bundles[:1]):
            push = {"commit": commit, "bundle_base64": base64.b64encode(bundle).decode(), "yaml": body["yaml"], "message": "m"}
            good(OLD, "POST", f"/api/v1/starters/{name}/push", push, owner)
            good(OLD, "POST", f"/api/v1/starters/{name}/publish", {"selector": "latest", "version": f"1.{number}", "commit": commit, "notes": ["", "n 🎉"][number % 2]}, owner | key())
        for person in list(people.values())[: n % 4]:
            if body["visibility"] == "public":
                said = good(OLD, "POST", f"/api/v1/starters/{name}/discussions", {"body": LONG[: 10 + n]}, person)
                good(OLD, "POST", f"/api/v1/starters/{name}/discussions", {"body": "reply", "parent_id": said["id"]}, person)
                good(OLD, "POST", f"/api/v1/starters/{name}/star", headers=person)
                good(OLD, "GET", f"/api/v1/starters/{name}/archive")
    fork = good(OLD, "POST", "/api/v1/starters/s.sample-1/fork", headers=people["carol"])
    names.append(fork["id"])
    blocks = []
    for n in range(9):
        owner = people[["alice", "bob"][n % 2]]
        kind = "gif"[n % 3]
        name = f"{kind}.part-{n}"
        for version in range(1 + n % 3):
            body = {"id": name, "description": ["", LONG[:200]][n % 2], "visibility": "private" if n == 6 else "public"}
            if kind == "g":
                body["text"] = f"# {n} {version}\n" + LONG[: n * 20000]
            elif kind == "i":
                body["archive_base64"] = zipped("isi.yaml", f"isi:\n  part-{n}:\n    model: fast\n# {version}\n")
            else:
                body["archive_base64"] = zipped("function.yaml", f"functions:\n  part-{n}:\n    description: x\n# {version}\n")
            code, answer, _ = ask(OLD, "POST", "/api/v1/blocks", body, owner | key())
            assert code == 201, (name, code, answer[:300])
        good(OLD, "GET", f"/api/v1/blocks/{name}/download", headers=owner)
        blocks.append(name)
    code, _, cookies = ask(OLD, "POST", "/auth/attempt", {"identity_kind": "carbon"}, {"origin": WEBSITE})
    half = "; ".join(cookies)
    assert code == 200
    (WORK / "people.json").write_text(json.dumps({"people": people, "names": names, "blocks": blocks, "half": half}))
    passed(f"{len(names)} starters, {len(blocks)} blocks, 3 sign-ins and a half-finished one on today's server")


def answers():
    saved = json.loads((WORK / "people.json").read_text())
    who = {"nobody": {}, **saved["people"]}
    paths = ["/api/v1/starters", "/api/v1/starters?q=n%C3%A4me", "/api/v1/starters?visibility=private", "/api/v1/blocks", "/api/v1/blocks?q=part",
             "/api/v1/search?q=sample", "/api/v1/search", "/api/v1/starters/s.nothing", "/auth/cli/status"]
    paths += [f"/api/v1/starters/{n}{p}" for n in saved["names"] for p in ("", "/versions", "/commits", "/files", "/discussions")]
    paths += [f"/api/v1/blocks/{n}{p}" for n in saved["blocks"] for p in ("", "/versions", "/content")]
    return saved, who, paths


def one(copy, path, headers):
    code, body, _ = ask(copy, "GET", path, headers=headers)
    # Today's order of starters is random, so lists of them are compared by id.
    if path.startswith(("/api/v1/starters?", "/api/v1/search")) or path == "/api/v1/starters":
        body = b"\n".join(sorted(json.dumps(x, sort_keys=True).encode() for x in json.loads(body)))
    return [code, hashlib.sha256(body).hexdigest(), len(body)]


def all_of(copy):
    saved, who, paths = answers()
    with pool.ThreadPoolExecutor(8) as many:
        jobs = {f"{name} {path}": many.submit(one, copy, path, headers) for name, headers in who.items() for path in paths}
        seen = {name: job.result() for name, job in jobs.items()}
    for n in saved["names"]:  # last, because each one counts a download
        owner = next((h for h in who.values() if h and ask(copy, "GET", f"/api/v1/starters/{n}", headers=h)[0] == 200), {})
        code, body, _ = ask(copy, "GET", f"/api/v1/starters/{n}/archive", headers=owner)
        seen[f"archive {n}"] = [code, hashlib.sha256(body).hexdigest(), len(body)]
    return seen


def before():
    seen = all_of(OLD)
    # The archives above added one download each; ask for the pages again, without archives.
    saved, who, paths = answers()
    with pool.ThreadPoolExecutor(8) as many:
        jobs = {f"{name} {path}": many.submit(one, OLD, path, headers) for name, headers in who.items() for path in paths}
        seen.update({name: job.result() for name, job in jobs.items()})
    (WORK / "old.json").write_text(json.dumps(seen))
    codes = sorted({v[0] for v in seen.values()})
    passed(f"remembered {len(seen)} answers of today's server, status codes {codes}, {sum(v[2] for v in seen.values())} bytes")


def after():
    old = json.loads((WORK / "old.json").read_text())
    for copy in COPIES[:1]:
        new = all_of(copy)
        different = [(name, old[name], new.get(name)) for name in old if old[name] != new.get(name)]
        assert not different and new.keys() == old.keys(), f"{len(different)} of {len(old)} differ: {different[:12]}"
        passed(f"{copy}: all {len(old)} answers are the same, byte for byte")
    saved = json.loads((WORK / "people.json").read_text())
    state = next(c.split("=", 1)[1] for c in saved["half"].split("; ") if c.startswith("starter_login_state="))
    code, answer, _ = ask(COPIES[1], "POST", "/auth/callback", {"state": state, "code": "sac_dora_1"}, {"origin": WEBSITE, "cookie": saved["half"]})
    assert code == 200 and json.loads(answer)["authenticated"], (code, answer)
    passed("the sign-in that was half finished on today's server is finished on the new one")
    owner = saved["people"]["alice"]
    release = {"selector": "latest", "version": "9.0", "notes": "after the move"}
    good(COPIES[0], "POST", "/api/v1/starters/s.sample-0/publish", release, owner | key())
    assert good(COPIES[1], "GET", "/api/v1/starters/s.sample-0/versions")[-1]["version"] == "9.0"
    passed("a moved starter can be released again by its owner")


if __name__ == "__main__":
    globals()[sys.argv[1]](*sys.argv[2:])
