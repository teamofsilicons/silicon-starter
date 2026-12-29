"""Every call of the API over HTTP: the normal case, without a sign-in, with somebody else's, and with wrong input.

Half of the calls go to each copy. At the end it compares with the routes in the source, so a new call without a
case here is noticed. two-copies.sh runs it.
"""
import base64
import hashlib
import hmac
import io
import json
import re
import sys
import time
import uuid
import zipfile

from check import COPIES, WEBSITE, WORK, YAML, ask, key, passed, sign_in

BLOCK_LIMIT = 12 * 1024 * 1024
done, wrong, count = set(), [], [0]
routes = {
    (method.upper(), path)
    for path, methods in re.findall(r'\.route\(\s*"([^"]+)",\s*((?:\.?(?:get|post)\([\w:]+\)\s*)+)', (WORK / "lib.rs").read_text())
    for method in re.findall(r"(get|post)\(", methods)
}


def pattern(method, path):
    path = path.split("?")[0]
    for route in routes:
        if route[0] == method and re.fullmatch(re.sub(r"\{\w+\}", "[^/]+", route[1]), path):
            return route
    return None


def call(expected, method, path, body=None, headers=None, has=None, hasnt=None):
    count[0] += 1
    copy = COPIES[count[0] % 2]
    code, answer, cookies = ask(copy, method, path, body, headers)
    text = answer.decode("utf-8", "replace")
    if code != expected or (has and has not in text) or (hasnt and hasnt in text):
        wrong.append(f"{method} {path[:90]} on {copy}: {code}, expected {expected}: {text[:160]!r}")
    if code < 400:
        done.add(pattern(method, path))
    try:
        return json.loads(answer) if answer else {}, cookies
    except ValueError:
        return {}, cookies


def packed(name, text):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr(name, text)
    return base64.b64encode(out.getvalue()).decode()


def starters(alice, bob):
    bundle = base64.b64encode((WORK / "garden.bundle").read_bytes()).decode()
    commit = (WORK / "garden.commit").read_text().strip()
    push = {"commit": commit, "bundle_base64": bundle, "yaml": YAML, "message": "m"}
    new = {"id": "s.open", "name": "Open", "description": "d", "yaml": YAML, "tags": ["t"]}
    base = "/v1/starters"
    call(201, "POST", base, new, alice, has="c:alice")
    call(201, "POST", base, {**new, "id": "s.hidden", "visibility": "private"}, alice)
    call(201, "POST", base, {**new, "id": "s.draft"}, alice)
    call(401, "POST", base, {**new, "id": "s.other"})
    call(409, "POST", base, new, bob, has="taken")
    for bad in ("open", "s.", "s.Upper", "s.a.b", "s.a/b", "g.a"):
        call(400, "POST", base, {**new, "id": bad}, alice)
    call(400, "POST", base, {**new, "id": "s.bad", "yaml": "a: ["}, alice)
    call(400, "POST", base, {**new, "id": "s.bad", "yaml": "silicon: {}"}, alice)
    call(400, "POST", base, b"{", alice)
    call(422, "POST", base, {"id": "s.bad"}, alice)
    call(415, "POST", base, b"{}", {**alice, "content-type": "text/plain"})
    call(403, "POST", base, {**new, "id": "s.bad"}, {**alice, "origin": "https://example.com"})
    for who, sees in ((alice, True), (bob, False), ({}, False)):
        for path in (base, f"{base}?q=open", "/v1/search?q=open", "/v1/search", f"{base}?owner=c:alice"):
            call(200, "GET", path, headers=who, has="s.open")
        for path in (base, "/v1/search?q=hidden", f"{base}?visibility=private"):
            call(200, "GET", path, headers=who, **({"has": "s.hidden"} if sees else {"hasnt": "s.hidden"}))
    call(400, "GET", f"{base}?visibility=secret")
    call(200, "GET", f"{base}?owner=c:nobody", hasnt="s.open")

    one = f"{base}/s.open"
    call(404, "GET", f"{one}/archive")
    call(200, "GET", f"{one}/files", has='"draft":true')
    call(400, "POST", f"{one}/publish", {"selector": "latest", "version": "1.0"}, alice | key(), has="bundle_required")
    call(401, "POST", f"{one}/push", push)
    call(403, "POST", f"{one}/push", push, bob)
    call(403, "POST", f"{one}/push", push, {**alice, "x-starter-mode": "download"})
    call(404, "POST", f"{base}/s.nothing/push", push, alice)
    call(400, "POST", f"{one}/push", {**push, "bundle_base64": "?"}, alice)
    call(400, "POST", f"{one}/push", {**push, "commit": "abc"}, alice)
    call(400, "POST", f"{one}/push", {**push, "yaml": "- a"}, alice)
    call(413, "POST", f"{one}/push", {**push, "bundle_base64": "A" * 2_200_000}, alice)
    call(200, "POST", f"{one}/push", push, alice, has=commit)
    call(200, "POST", f"{base}/s.hidden/push", push, alice)
    call(200, "GET", one, has='"id":"s.open"')
    call(200, "GET", f"{one}/files", has="notes/ü.md")
    call(200, "GET", f"{one}/commits")

    release = {"selector": "latest", "version": "1.0", "notes": "n"}
    call(401, "POST", f"{one}/publish", release, key())
    call(403, "POST", f"{one}/publish", release, bob | key())
    call(400, "POST", f"{one}/publish", release, alice)
    call(400, "POST", f"{one}/publish", release, {**alice, "idempotency-key": "short"})
    call(404, "POST", f"{base}/s.nothing/publish", release, alice | key())
    call(400, "POST", f"{one}/publish", {**release, "version": "one"}, alice | key())
    call(409, "POST", f"{one}/publish", {**release, "commit": "b" * 40}, alice | key())
    again = alice | key()
    first, _ = call(200, "POST", f"{one}/publish", release, again, has='"version":"1.0"')
    if call(200, "POST", f"{one}/publish", release, again)[0] != first:
        wrong.append("the same release action gave another answer")
    call(409, "POST", f"{one}/publish", {**release, "notes": "changed"}, again)
    call(409, "POST", f"{one}/publish", release, alice | key())
    call(200, "POST", f"{one}/publish", {**release, "version": "1.1"}, alice | key())
    call(200, "POST", f"{base}/s.hidden/publish", {**release, "commit": commit}, alice | key())
    call(409, "POST", f"{base}/s.hidden/publish", {**release, "version": "0.9"}, alice | key())

    call(200, "GET", f"{one}/archive", has=commit)
    call(200, "GET", f"{one}/archive?ref=1.0", has=commit)
    call(404, "GET", f"{one}/archive?ref=7.7")
    call(401, "GET", f"{one}/archive?mode=pull")
    call(200, "GET", f"{one}/archive?mode=pull", headers=bob)
    call(401, "GET", f"{one}/archive", headers={"x-starter-mode": "dev"})
    call(404, "GET", f"{base}/s.hidden/archive", headers=bob)
    call(200, "GET", f"{base}/s.hidden/archive", headers=alice)
    call(404, "GET", f"{base}/s.draft/archive")
    for part in ("", "/versions", "/commits", "/files"):
        call(200, "GET", f"{one}{part}")
        call(200, "GET", f"{base}/s.hidden{part}", headers=alice)
        call(404, "GET", f"{base}/s.hidden{part}", headers=bob)
        call(404, "GET", f"{base}/s.hidden{part}")
        call(404, "GET", f"{base}/s.nothing{part}")

    said, _ = call(201, "POST", f"{one}/discussions", {"body": "hi 👋"}, bob, has="c:bob")
    call(201, "POST", f"{one}/discussions", {"body": "yes", "parent_id": said.get("id")}, alice)
    call(401, "POST", f"{one}/discussions", {"body": "hi"})
    call(400, "POST", f"{one}/discussions", {"body": " "}, bob)
    call(422, "POST", f"{one}/discussions", {}, bob)
    call(404, "POST", f"{base}/s.hidden/discussions", {"body": "hi"}, bob)
    call(201, "POST", f"{base}/s.hidden/discussions", {"body": "mine"}, alice)
    call(200, "GET", f"{one}/discussions", has="👋")
    call(200, "GET", f"{base}/s.hidden/discussions", headers=alice, has="mine")
    call(200, "GET", f"{base}/s.hidden/discussions", headers=bob, hasnt="mine")

    call(200, "POST", f"{one}/star", headers=bob, has='"stars":1')
    call(200, "POST", f"{one}/star", headers=alice, has='"stars":2')
    call(200, "POST", f"{one}/star", headers=alice, has='"stars":2')
    call(401, "POST", f"{one}/star")
    call(404, "POST", f"{base}/s.hidden/star", headers=bob)
    copied, _ = call(201, "POST", f"{one}/fork", headers=bob, has="(fork)")
    call(200, "GET", f"{base}/{copied.get('id')}/archive", has=commit)
    call(200, "POST", f"{base}/{copied.get('id')}/push", push, bob)
    call(403, "POST", f"{base}/{copied.get('id')}/push", push, alice)
    call(401, "POST", f"{one}/fork")
    call(404, "POST", f"{base}/s.hidden/fork", headers=bob)
    call(405, "POST", one, {}, alice)


def blocks(alice, bob):
    base = "/v1/blocks"
    gene = {"id": "g.open", "description": "d", "text": "# Text ä"}
    part = {"id": "i.part", "archive_base64": packed("isi.yaml", "isi:\n  part:\n    model: fast\n")}
    tool = {"id": "f.tool", "archive_base64": packed("function.yaml", "functions:\n  tool:\n    description: d\n")}
    call(201, "POST", base, gene, alice | key(), has="g.open")
    call(201, "POST", base, {**gene, "id": "g.hidden", "visibility": "private"}, alice | key())
    call(201, "POST", base, part, alice | key())
    call(201, "POST", base, tool, alice | key())
    call(201, "POST", base, {**gene, "text": "# Second"}, alice | key())
    call(401, "POST", base, gene, key())
    call(409, "POST", base, {**gene, "text": "# Mine"}, bob | key(), has="taken")
    call(409, "POST", base, {**gene, "visibility": "private"}, alice | key())
    call(400, "POST", base, gene, alice)
    call(400, "POST", base, {**gene, "id": "x.open"}, alice | key())
    call(400, "POST", base, {**gene, "text": " "}, alice | key())
    call(400, "POST", base, {"id": "i.part", "text": "no"}, alice | key())
    call(400, "POST", base, {"id": "i.part", "archive_base64": "?"}, alice | key())
    call(400, "POST", base, {"id": "i.part", "archive_base64": base64.b64encode(b"no zip").decode()}, alice | key())
    call(400, "POST", base, {"id": "i.part", "archive_base64": packed("other.txt", "x")}, alice | key())
    call(413, "POST", base, {"id": "i.part", "archive_base64": "A" * (BLOCK_LIMIT + 10)}, alice | key())
    for who, sees in ((alice, True), (bob, False), ({}, False)):
        for path in (base, f"{base}?q=SECOND", "/v1/search?q=open"):
            call(200, "GET", path, headers=who, has="g.open")
        call(200, "GET", base, headers=who, **({"has": "g.hidden"} if sees else {"hasnt": "g.hidden"}))
    call(400, "GET", f"{base}?visibility=secret")
    for tail in ("", "/versions", "/content", "/download"):
        call(200, "GET", f"{base}/g.open{tail}")
        call(200, "GET", f"{base}/gene:open{tail}")
        call(200, "GET", f"{base}/i.part{tail}")
        call(200, "GET", f"{base}/f.tool{tail}")
        call(200, "GET", f"{base}/g.hidden{tail}", headers=alice)
        call(404, "GET", f"{base}/g.hidden{tail}", headers=bob)
        call(404, "GET", f"{base}/g.hidden{tail}")
        call(404, "GET", f"{base}/g.nothing{tail}")
        call(400, "GET", f"{base}/nothing{tail}")
    first = hashlib.sha256(gene["text"].encode()).hexdigest()
    call(200, "GET", f"{base}/g.open/content", has="# Second")
    call(200, "GET", f"{base}/g.open/content?version={first}", has="# Text ä")
    call(200, "GET", f"{base}/g.open@{first}/content", has="# Text ä")
    call(404, "GET", f"{base}/g.open/content?version=7")


def sign_ins(alice):
    call(200, "GET", "/healthz", has="ok")
    call(200, "GET", "/health", has="ok")
    call(200, "GET", "/readyz")
    call(200, "GET", "/v1/openapi.json", has="openapi")
    slt = lambda name="eve": {"slt": f"slt_{name}_{uuid.uuid4().hex}"}
    once = lambda: {"idempotency-key": str(uuid.uuid4())}
    call(200, "POST", "/v1/auth/cli", slt(), once(), has="session_id")
    call(400, "POST", "/v1/auth/cli", slt())
    call(400, "POST", "/v1/auth/cli", {}, once())
    call(403, "POST", "/v1/auth/cli", slt(), {**once(), "origin": "https://example.com"})
    call(403, "POST", "/v1/auth/cli", {**slt(), "browser": True}, once())
    call(503, "POST", "/v1/auth/cli", {"slt": "wrong"}, once())
    call(503, "POST", "/v1/auth/cli", {"slt": "slt_refused_1"}, once(), has="Not a valid token")
    answer, cookies = call(200, "POST", "/v1/auth/cli", {**slt("frank"), "browser": True}, {**once(), "origin": WEBSITE})
    if "session_id" in answer or not any(c.startswith("starter_session=") for c in cookies):
        wrong.append("a browser must get its session only as a cookie")

    call(200, "POST", "/v1/auth/cli/start", headers={"origin": WEBSITE}, has="user_code")
    call(403, "POST", "/v1/auth/cli/start", headers={"origin": "https://example.com"})
    device = {"device_code": f"sad_dave_{uuid.uuid4().hex}"}
    same = once()
    first, _ = call(200, "POST", "/v1/auth/cli/complete", device, same, has="session_id")
    second, _ = call(200, "POST", "/v1/auth/cli/complete", device, same)
    if first.get("session_id") != second.get("session_id"):
        wrong.append("the same device sign-in gave two sessions")
    call(400, "POST", "/v1/auth/cli/complete", {"device_code": f"sad_dave_{uuid.uuid4().hex}"}, same)
    call(400, "POST", "/v1/auth/cli/complete", {}, once())
    call(400, "POST", "/v1/auth/cli/complete", {"device_code": "sad_refused_1"}, once(), has="invalid_grant")
    call(403, "POST", "/v1/auth/cli/complete", device, {**once(), "origin": "https://example.com"})

    call(200, "GET", "/v1/auth/session", headers=alice, has='"authenticated":true')
    call(200, "GET", "/v1/auth/session", has='"authenticated":false')
    call(401, "GET", "/v1/starters", headers={"x-starter-session": "unknown", "x-starter-context": "unknown"})
    call(409, "GET", "/v1/starters", headers={**alice, "x-starter-context": "other"}, has="context_changed")
    call(409, "GET", "/v1/starters", headers={"x-starter-context": "other"})

    call(307, "GET", "/v1/auth/login?identity_kind=carbon&return_to=%2Fexplore")
    call(400, "GET", "/v1/auth/login?identity_kind=silicon")
    call(400, "GET", "/v1/auth/login")
    call(400, "GET", "/v1/auth/login?identity_kind=carbon&return_to=https%3A%2F%2Fexample.com")
    site = {"origin": WEBSITE}
    call(403, "POST", "/v1/auth/attempt", {"identity_kind": "carbon"}, {"origin": "https://example.com"})
    call(400, "POST", "/v1/auth/attempt", {"identity_kind": "silicon"}, site)
    call(422, "POST", "/v1/auth/attempt", {}, site)

    def browser(name, jar=None):
        """Signs one more account in to the same browser and returns its cookies."""
        jar = dict(jar or {})
        cookie = lambda: {**site, "cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
        _, cookies = call(200, "POST", "/v1/auth/attempt", {"identity_kind": "carbon"}, cookie(), has="login_url")
        jar.update(c.split("=", 1) for c in cookies)
        state = jar.get("starter_login_state")
        code = f"sac_{name}_{uuid.uuid4().hex}"
        call(401, "POST", "/v1/auth/callback", {"state": "0" * 64, "code": code}, cookie())
        call(401, "POST", "/v1/auth/callback", {"state": state, "code": code}, site)
        call(401, "POST", "/v1/auth/callback", {"state": state, "error": "access_denied"}, cookie(), has="not completed")
        call(403, "POST", "/v1/auth/callback", {"state": state, "code": code}, {**cookie(), "origin": "https://example.com"})
        _, cookies = call(200, "POST", "/v1/auth/callback", {"state": state, "code": code}, cookie(), has='"authenticated":true')
        jar.update(c.split("=", 1) for c in cookies)
        return jar, cookie

    jar, _ = browser("gina")
    jar, cookie = browser("hugo", jar)
    seen, _ = call(200, "GET", "/v1/auth/session", headers=cookie(), has="c:hugo")
    mine = {**cookie(), "x-starter-context": seen.get("context_id", "")}
    both, _ = call(200, "GET", "/v1/auth/contexts", headers=mine, has="c:gina")
    call(409, "GET", "/v1/auth/contexts", headers=cookie())
    call(200, "GET", "/v1/auth/session", has='"authenticated":false')
    gina = next((c["context_id"] for c in both.get("contexts", []) if not c["selected"]), "")
    call(400, "POST", "/v1/auth/context", {}, mine)
    call(503, "POST", "/v1/auth/context", {"context_id": "unknown"}, mine)
    call(403, "POST", "/v1/auth/context", {"context_id": gina}, {**mine, "origin": "https://example.com"})
    _, cookies = call(200, "POST", "/v1/auth/context", {"context_id": gina}, mine, has=gina)
    jar.update(c.split("=", 1) for c in cookies)
    mine = {**cookie(), "x-starter-context": gina}
    call(200, "GET", "/v1/auth/session", headers=mine, has="c:gina")

    call(200, "POST", "/v1/auth/upload", headers=mine, has="permission")
    call(401, "POST", "/v1/auth/upload")
    call(403, "POST", "/v1/auth/logout", headers={**mine, "origin": "https://example.com"})
    _, cookies = call(200, "POST", "/v1/auth/logout", headers=mine, has='"authenticated":true')
    call(401, "GET", "/v1/auth/contexts", headers=mine)
    jar.update(c.split("=", 1) for c in cookies)
    call(200, "GET", "/v1/auth/session", headers=cookie(), has="c:hugo")
    gone = sign_in(COPIES[0], "ivan")
    call(200, "POST", "/v1/auth/logout", headers=gone, has='"authenticated":false')
    call(401, "GET", "/v1/starters", headers=gone)
    call(200, "POST", "/v1/auth/logout", has='"authenticated":false')


def webhook(alice):
    who, _ = call(200, "GET", "/v1/auth/session", headers=alice)
    event = {
        "app_id": "starter", "event_id": "calls-1", "type": "account.updated", "occurred_at": "2026-12-26T01:02:03.123456789Z",
        "data": {"account": {"id": "c:alice-2"}, "uuid": who["actor"]["uuid"]},
    }

    def send(expected, value, secret=b"webhook-test", age=0, drop=None):
        body, now = value if isinstance(value, bytes) else json.dumps(value).encode(), str(int(time.time()) - age)
        signature = hmac.new(secret, now.encode() + b"." + body, hashlib.sha256).hexdigest()
        headers = {"x-accounts-timestamp": now, "x-accounts-signature": f"v1=00,v1={signature}"}
        headers.pop(drop, None)
        call(expected, "POST", "/v1/webhooks/accounts", body, headers)

    send(204, event)
    send(204, event)
    call(200, "GET", "/v1/starters/s.open", has="c:alice-2")
    call(200, "GET", "/v1/blocks/g.open", has="c:alice-2")
    older = {**event, "event_id": "calls-2", "occurred_at": "2026-12-26T01:02:03.123456788Z"}
    send(204, {**older, "data": {**event["data"], "account": {"id": "c:older"}}})
    call(200, "GET", "/v1/starters/s.open", has="c:alice-2")
    send(204, {**event, "event_id": "calls-3", "type": "something.else"})
    send(401, event, secret=b"wrong")
    send(401, event, age=400)
    send(401, event, drop="x-accounts-timestamp")
    send(401, event, drop="x-accounts-signature")
    send(403, {**event, "app_id": "other"})
    send(400, {**event, "event_id": ""})
    send(400, {**event, "event_id": "calls-4", "data": {"uuid": "no"}})
    send(400, b"{")


def old_addresses(alice):
    """Programs from before 0.6 and the website use them. They give the same answers, and lists as a whole."""
    one = "starters/s.open"
    for old, new in (
        (f"/api/v1/{one}", f"/v1/{one}"), (f"/api/v1/{one}/files", f"/v1/{one}/files"), ("/auth/cli/status", "/v1/auth/session"),
        (f"/api/v1/{one}/archive", f"/v1/{one}/archive"), (f"/api/v1/{one}/download", f"/v1/{one}/archive"),
        ("/api/v1/blocks/g.open/download", "/v1/blocks/g.open/content"),
    ):
        first, _ = call(200, "GET", new, headers=alice)
        second, _ = call(200, "GET", old, headers=alice)
        for answer in (first, second):
            answer.pop("downloads", None)
        if first != second:
            wrong.append(f"{old} is not the same as {new}")
    for part in ("starters", "blocks", "search?q=open", f"{one}/versions", f"{one}/discussions"):
        page, _ = call(200, "GET", f"/v1/{part}", headers=alice)
        whole, _ = call(200, "GET", f"/api/v1/{part}", headers=alice)
        if page != {"items": whole, "next": None}:
            wrong.append(f"/api/v1/{part} is not the whole list")
    call(400, "GET", "/v1/starters?limit=0", has="invalid_page")
    call(404, "GET", "/api/v1/nothing", has="no_such_address")


def browser_rules():
    """Only the website may call from a browser."""
    for origin, allowed in ((WEBSITE, WEBSITE), ("https://example.com", None)):
        import http.client
        connection = http.client.HTTPConnection(COPIES[0], timeout=30)
        connection.request("OPTIONS", "/v1/blocks", headers={
            "origin": origin, "access-control-request-method": "POST", "access-control-request-headers": "x-starter-upload",
        })
        response = connection.getresponse()
        seen = response.headers.get("access-control-allow-origin")
        if (seen == origin) != (allowed is not None):
            wrong.append(f"a browser on {origin} was told {seen}")


alice, bob = sign_in(COPIES[0], "alice"), sign_in(COPIES[1], "bob")
starters(alice, bob)
blocks(alice, bob)
sign_ins(alice)
webhook(alice)
old_addresses(alice)
browser_rules()
missing = routes - done
if missing:
    wrong.append(f"no good answer from: {sorted(missing)}")
if wrong:
    print("\n".join(wrong))
    sys.exit(f"{len(wrong)} of {count[0]} calls were not as expected")
passed(f"{count[0]} calls to all {len(routes)} routes: normal, without sign-in, somebody else's sign-in, wrong input")
