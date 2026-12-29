"""The questions of the two copies test, asked from outside like any client. two-copies.sh runs it.

It uses the addresses from before 0.6, as installed programs do. calls.py uses the ones of today.
"""
import base64
import concurrent.futures as pool
import hashlib
import hmac
import http.client
import json
import os
import pathlib
import sys
import threading
import time
import uuid

COPIES = tuple(os.environ.get("COPIES", "copy-1:8080 copy-2:8080").split())
WEBSITE = "http://127.0.0.1:5173"
WORK = pathlib.Path(os.environ.get("WORK", "/work"))
YAML = (
    "silicon:\n  id: si:starter\n  timezone: UTC\nisi:\n  registry:\n    model: fast\n"
    "access:\n  registry: []\nflow: []\n# grüße 🌱\n"
)


def ask(copy, method, path, body=None, headers=None, timeout=60):
    """One request on a connection of its own. Returns status, body as bytes, and the cookies it set."""
    connection = http.client.HTTPConnection(copy, timeout=timeout)
    try:
        data = body if isinstance(body, bytes) or body is None else json.dumps(body).encode()
        sent = {"content-type": "application/json", **(headers or {})}
        try:
            connection.request(method, path, data, sent)
        except (BrokenPipeError, ConnectionResetError):
            pass  # A body that is too large is refused before all of it was read; the answer is there already.
        response = connection.getresponse()
        cookies = [line.split(";")[0] for line in response.headers.get_all("set-cookie") or []]
        return response.status, response.read(), cookies
    finally:
        connection.close()


def good(copy, method, path, body=None, headers=None, status=(200, 201)):
    code, answer, _ = ask(copy, method, path, body, headers)
    assert code in status, f"{copy} {method} {path}: {code} {answer[:300]}"
    return json.loads(answer) if answer else None


def sign_in(copy, name):
    code, answer, _ = ask(
        copy, "POST", "/auth/cli", {"slt": f"slt_{name}_{uuid.uuid4().hex}"}, {"idempotency-key": str(uuid.uuid4())}
    )
    assert code == 200, f"sign-in: {code} {answer[:300]}"
    answer = json.loads(answer)
    return {"x-starter-session": answer["session_id"], "x-starter-context": answer["context_id"]}


def key():
    return {"idempotency-key": uuid.uuid4().hex}


def passed(text):
    print(f"  ok   {text}", flush=True)


def shared():
    """Point 1: what one copy saves, the other one can read at once."""
    one, two = COPIES
    alice = sign_in(one, "alice")
    status = good(two, "GET", "/auth/cli/status", headers=alice)
    assert status["authenticated"] and status["actor"]["id"] == "c:alice", status
    passed("a sign-in on copy 1 works on copy 2")

    code, answer, cookies = ask(one, "POST", "/auth/attempt", {"identity_kind": "carbon"}, {"origin": WEBSITE})
    assert code == 200, answer
    state = next(c.split("=", 1)[1] for c in cookies if c.startswith("starter_login_state="))
    browser = {"origin": WEBSITE, "cookie": "; ".join(cookies)}
    finish = {"state": state, "code": f"sac_bob_{uuid.uuid4().hex}"}
    code, answer, more = ask(two, "POST", "/auth/callback", finish, browser)
    assert code == 200 and json.loads(answer)["authenticated"], (code, answer)
    browser["cookie"] += "; " + next(c for c in more if c.startswith("starter_session="))
    assert good(one, "GET", "/auth/session", headers=browser)["authenticated"]
    passed("a browser sign-in begun on copy 1 is finished on copy 2")

    starter = {"id": "s.garden", "name": "Garden 🌱", "description": "", "yaml": YAML, "tags": ["ä", "b"]}
    made = good(one, "POST", "/api/v1/starters", starter, alice)
    assert good(two, "GET", "/api/v1/starters/s.garden") == made
    bundle = (WORK / "garden.bundle").read_bytes()
    commit = (WORK / "garden.commit").read_text().strip()
    push = {"commit": commit, "bundle_base64": base64.b64encode(bundle).decode(), "yaml": YAML, "message": "first"}
    good(one, "POST", "/api/v1/starters/s.garden/push", push, alice)
    archive = good(two, "GET", "/api/v1/starters/s.garden/archive")
    assert base64.b64decode(archive["bundle_base64"]) == bundle and archive["commit"] == commit
    files = good(two, "GET", "/api/v1/starters/s.garden/files")
    assert {"silicon.yaml", "notes/ü.md"} <= {f["path"] for f in files["files"]}, files
    passed("a pushed starter comes back byte for byte from copy 2, and its files can be read")

    release = {"selector": "latest", "version": "1.0", "notes": "erste 🎉"}
    action = key()
    first = good(one, "POST", "/api/v1/starters/s.garden/publish", release, alice | action)
    assert good(two, "POST", "/api/v1/starters/s.garden/publish", release, alice | action) == first
    assert good(two, "GET", "/api/v1/starters/s.garden/versions") == [first]
    passed("a release from copy 1 is on copy 2, and repeating the same action there changes nothing")

    gene = {"id": "g.calm", "description": "quiet", "visibility": "public", "text": "# Ruhe 🌙\n" * 2000}
    permission = good(one, "POST", "/auth/upload", headers=alice)["permission"]
    straight = {"x-starter-upload": permission, "x-starter-context": alice["x-starter-context"], "origin": WEBSITE}
    good(two, "POST", "/api/v1/blocks", gene, straight | key())
    assert ask(one, "POST", "/api/v1/blocks", gene, straight | key())[0] == 401
    assert good(one, "GET", "/api/v1/blocks/g.calm/content")["text"] == gene["text"]
    passed("an upload permission from copy 1 works on copy 2, once, and copy 1 has the block")

    dora = sign_in(two, "dora.acme-c56d03")
    assert json.loads(ask(one, "GET", "/auth/cli/status", headers=dora)[1])["actor"]["id"] == "c:dora.acme-c56d03"
    passed("the account of an organization can sign in")

    carol = sign_in(two, "carol")
    said = good(two, "POST", "/api/v1/starters/s.garden/discussions", {"body": "schön 👍"}, carol)
    assert good(one, "GET", "/api/v1/starters/s.garden/discussions") == [said]
    passed("a comment on copy 2 is on copy 1")

    with pool.ThreadPoolExecutor(24) as people:
        both = lambda n: COPIES[n % 2]
        before = good(one, "GET", "/api/v1/starters/s.garden")
        list(people.map(lambda n: good(both(n), "GET", "/api/v1/starters/s.garden/archive"), range(100)))
        list(people.map(lambda n: good(both(n), "POST", "/api/v1/starters/s.garden/star", headers=carol), range(40)))
        after = good(two, "GET", "/api/v1/starters/s.garden")
        assert after["downloads"] - before["downloads"] == 100 and after["stars"] - before["stars"] == 1, after
        passed("100 downloads at the same time on both copies are all counted, and 40 stars of one account are one")

        race = {**starter, "id": "s.race", "visibility": "private"}
        codes = list(people.map(lambda n: ask(both(n), "POST", "/api/v1/starters", race, alice)[0], range(20)))
        assert sorted(codes) == [201] + [409] * 19, codes
        good(one, "POST", "/api/v1/starters/s.race/push", push, alice)
        send = lambda n: ask(
            both(n), "POST", "/api/v1/starters/s.race/publish", {**release, "notes": str(n)}, alice | key()
        )[0]
        codes = list(people.map(send, range(20)))
        assert sorted(codes) == [200] + [409] * 19, codes
        assert len(good(two, "GET", "/api/v1/starters/s.race/versions", headers=alice)) == 1
        block = lambda n: ask(both(n), "POST", "/api/v1/blocks", {**gene, "id": "g.race"}, [alice, carol][n % 2] | key())
        codes = [answer[0] for answer in people.map(block, range(6))]
        owner = good(one, "GET", "/api/v1/blocks/g.race")["owner"]
        assert set(codes) <= {201, 409} and 201 in codes and owner in ("c:alice", "c:carol"), codes
        assert len(good(two, "GET", "/api/v1/blocks/g.race/versions")) == 1
    passed("20 people wanting the same name or version at the same time: exactly one gets it")

    who = json.loads(ask(one, "GET", "/auth/cli/status", headers=alice)[1])["actor"]["uuid"]
    event = {
        "app_id": "starter", "event_id": "event-1", "type": "account.id_changed", "occurred_at": "2026-12-26T01:02:03Z",
        "data": {"uuid": who, "new_id": "c:alice-new.acme"},
    }
    body, now = json.dumps(event).encode(), str(int(time.time()))
    signature = hmac.new(b"webhook-test", now.encode() + b"." + body, hashlib.sha256).hexdigest()
    signed = {"x-accounts-timestamp": now, "x-accounts-signature": f"v1={signature}"}
    for copy in (one, two):
        assert ask(copy, "POST", "/webhooks/accounts", body, signed)[0] == 204
    assert good(two, "GET", "/api/v1/starters/s.garden")["owner"] == "c:alice-new.acme"
    passed("a new handle told to copy 1 is on copy 2, and hearing it twice is harmless")
    (WORK / "session.json").write_text(json.dumps(alice))


def pages():
    """Everything a person can read, as bytes."""
    alice = json.loads((WORK / "session.json").read_text())
    paths = ["/api/v1/starters", "/api/v1/blocks", "/api/v1/search?q=garden", "/auth/cli/status"]
    for starter in ("s.garden", "s.race"):
        paths += [f"/api/v1/starters/{starter}{part}" for part in ("", "/versions", "/commits", "/files", "/discussions")]
    for block in ("g.calm", "g.race"):
        paths += [f"/api/v1/blocks/{block}{part}" for part in ("", "/versions", "/content")]
    return alice, paths


def remember():
    alice, paths = pages()
    seen = {}
    for path in paths:
        answers = [ask(copy, "GET", path, headers=alice) for copy in COPIES]
        assert answers[0][:2] == answers[1][:2] and answers[0][0] == 200, (path, answers)
        seen[path] = hashlib.sha256(answers[0][1]).hexdigest()
    (WORK / "seen.json").write_text(json.dumps(seen))
    passed(f"both copies give the same bytes for {len(seen)} pages")


def same():
    """Point 5: new copies that kept nothing still have everything."""
    alice, paths = pages()
    seen = json.loads((WORK / "seen.json").read_text())
    for path in paths:
        for copy in COPIES:
            code, answer, _ = ask(copy, "GET", path, headers=alice)
            assert code == 200 and hashlib.sha256(answer).hexdigest() == seen[path], (copy, path, code)
    archive = good(COPIES[0], "GET", "/api/v1/starters/s.garden/archive")
    assert base64.b64decode(archive["bundle_base64"]) == (WORK / "garden.bundle").read_bytes()
    passed(f"both new copies give the same bytes as before for {len(seen)} pages, the sign-in included")


def load():
    """Point 4: people keep working while copy 1 is stopped. Sends requests like a load balancer: only to ready copies."""
    alice = json.loads((WORK / "session.json").read_text())
    ready, running, results, lock = dict.fromkeys(COPIES, True), [True], [], threading.Lock()

    def watch(copy):
        while running[0]:
            try:
                ready[copy] = ask(copy, "GET", "/readyz", timeout=2)[0] == 200
            except OSError:
                ready[copy] = False
            time.sleep(0.3)

    kinds = [
        ("GET", "/api/v1/starters/s.garden", None),
        ("GET", "/api/v1/starters/s.garden/archive", None),
        ("GET", "/api/v1/starters/s.garden/files", None),
        ("POST", "/api/v1/starters/s.garden/star", None),
        ("POST", "/api/v1/starters/s.garden/discussions", {"body": "while stopping"}),
        ("GET", "/auth/cli/status", None),
    ]

    def person(number):
        turn = number
        while running[0]:
            turn += 1
            open_copies = [copy for copy in COPIES if ready[copy]]
            copy = open_copies[turn % len(open_copies)] if open_copies else COPIES[1]
            method, path, body = kinds[turn % len(kinds)]
            try:
                code = ask(copy, method, path, body, alice)[0]
            except (OSError, http.client.HTTPException) as error:
                code = repr(error)
            with lock:
                results.append((time.time(), copy, path, code))

    threads = [threading.Thread(target=watch, args=(copy,)) for copy in COPIES]
    threads += [threading.Thread(target=person, args=(n,)) for n in range(12)]
    [t.start() for t in threads]
    time.sleep(12)
    running[0] = False
    [t.join() for t in threads]
    (WORK / "load.json").write_text(json.dumps(results))


def loaded():
    results = json.loads((WORK / "load.json").read_text())
    stopped = float((WORK / "stopped").read_text())
    wrong = [r for r in results if r[3] not in (200, 201)]
    assert not wrong, f"{len(wrong)} of {len(results)} failed, for example {wrong[:5]}"
    during = [r for r in results if r[1] == COPIES[0] and r[0] > stopped]
    later = [r for r in results if r[1] == COPIES[1] and r[0] > stopped + 3]
    assert during and later, "nothing ran on copy 1 while it stopped, or on copy 2 afterwards"
    passed(f"{len(results)} requests while copy 1 stopped: none failed, {len(during)} of them ended on copy 1 after SIGTERM")


def health(expected):
    """/healthz asks nobody, /readyz asks the database."""
    until = time.time() + 60
    while True:
        try:
            codes = [ask(copy, "GET", path, timeout=5)[0] for copy in COPIES for path in ("/healthz", "/readyz")]
        except OSError as error:
            codes = [repr(error)]
        if codes == [200, int(expected)] * 2:
            return passed(f"/healthz says 200 and /readyz says {expected}")
        assert time.time() < until, codes
        time.sleep(0.3)


if __name__ == "__main__":
    globals()[sys.argv[1]](*sys.argv[2:])
