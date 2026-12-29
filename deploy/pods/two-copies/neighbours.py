"""Stands in for Silicon Accounts and Briefcase in the two copies test. It knows no secret and keeps nothing on disk.

Each copy of the server has one beside it on 127.0.0.1, because the server speaks plain HTTP only to its own computer.
"""
import base64
import hashlib
import json
import threading
import time
import urllib.parse
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = "http://127.0.0.1:9100"
UPLOADS = {}
LOCK = threading.Lock()
ASKED = []


# Ed25519 (RFC 8032), because Python brings none. Only for this made-up key.
PRIME, ORDER = 2**255 - 19, 2**252 + 27742317777372353535851937790883648493
CURVE = -121665 * pow(121666, -1, PRIME) % PRIME
BASE = (
    15112221349535400772501151409588531511454012693041857206046113283949847762202,
    46316835694926478169428394003475163141307993866256225615783033603165251855960,
)


def add(a, b):
    (x1, y1, z1, t1), (x2, y2, z2, t2) = a, b
    m, n, k, d = (y1 - x1) * (y2 - x2), (y1 + x1) * (y2 + x2), 2 * CURVE * t1 * t2, 2 * z1 * z2
    e, f, g, h = n - m, d - k, d + k, n + m
    return e * f % PRIME, g * h % PRIME, f * g % PRIME, e * h % PRIME


def point(number):
    """That many times the base point, as 32 bytes."""
    total, step = (0, 1, 1, 0), (*BASE, 1, BASE[0] * BASE[1] % PRIME)
    while number:
        if number & 1:
            total = add(total, step)
        step, number = add(step, step), number >> 1
    unit = pow(total[2], -1, PRIME)
    x, y = total[0] * unit % PRIME, total[1] * unit % PRIME
    return (y | (x & 1) << 255).to_bytes(32, "little")


def number(*parts):
    return int.from_bytes(hashlib.sha512(b"".join(parts)).digest(), "little")


SEED = hashlib.sha512(b"made up").digest()
SECRET = int.from_bytes(SEED[:32], "little") & (2**254 - 8) | 2**254
PUBLIC = point(SECRET)


def sign(message):
    once = number(SEED[32:], message) % ORDER
    first = point(once)
    return first + ((once + number(first, PUBLIC, message) * SECRET) % ORDER).to_bytes(32, "little")


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def access_token(name, expiry):
    claims = {
        "iss": HERE, "aud": "starter", "sub": account(name)["uuid"], "mid": f"starter:{name}", "fid": name, "exp": expiry,
        "jti": str(uuid.uuid4()),
    }
    text = ".".join(b64(json.dumps(part).encode()) for part in ({"alg": "EdDSA", "kid": "k1"}, claims))
    return f"{text}.{b64(sign(text.encode()))}"


def claims_of(token):
    part = token.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4)))


def account(name):
    return {"uuid": str(uuid.uuid5(uuid.NAMESPACE_DNS, name)), "kind": "carbon", "id": f"c:{name}"}


def pair(name):
    expiry = int(time.time()) + 3600
    until = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(expiry + 86400))
    return {
        "access_token": access_token(name, expiry),
        "refresh_token": f"sar_{name}",
        "refresh_token_expires_at": until,
        "expires_in": 3600,
        "token_type": "Bearer",
        "account": account(name),
    }


class Neighbour(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, value, status=200):
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def body(self):
        return self.rfile.read(int(self.headers.get("content-length") or 0))

    def listen(self):
        """Nothing ever happens here, but it is said that nothing was missed."""
        if "sign_outs" not in self.path:
            return self.answer({"error": {"code": "stream_subscription_required", "message": "No subscription"}}, 409)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("connection", "close")
        self.end_headers()
        text = b": connected\n\nevent: reset\ndata: {}\nid: 1\n\nevent: ready\ndata: {}\n\n"
        try:
            while True:
                self.wfile.write(text)
                self.wfile.flush()
                time.sleep(15)
                text = b": heartbeat\n\n"
        except OSError:
            self.close_connection = True

    def do_GET(self):
        if self.path == "/.well-known/openid-configuration":
            return self.answer({
                "issuer": HERE, "authorization_endpoint": f"{HERE}/authorize", "token_endpoint": f"{HERE}/v1/oauth/token",
                "jwks_uri": f"{HERE}/.well-known/jwks.json",
            })
        if self.path == "/asked":
            return self.answer(len(ASKED))
        if self.path == "/.well-known/jwks.json":
            key = {"kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "use": "sig", "kid": "k1", "x": b64(PUBLIC)}
            return self.answer({"keys": [key]})
        if self.path.startswith("/v1/events/stream"):
            return self.listen()
        self.answer({"error": "not_found"}, 404)

    def do_PUT(self):
        content = self.body()
        upload = self.path.split("/")[-2]
        with LOCK:
            for item in UPLOADS.values():
                if item["upload_id"] == upload and item["size"] == len(content):
                    item["state"] = "staged"
                    return self.answer(item)
        self.answer({"error": "not_found"}, 404)

    def do_POST(self):
        body = self.body() or b"{}"
        if self.headers.get("content-type", "").startswith("application/x-www-form-urlencoded"):
            body = dict(urllib.parse.parse_qsl(body.decode()))
        else:
            body = json.loads(body)
        if self.path == "/v1/oauth/token":
            # The name of the account is part of the made-up token: slt_alice_anything
            token = body.get("slt") or body.get("code") or body.get("device_code") or body.get("refresh_token") or ""
            if "refused" in token:
                return self.answer({"error": "invalid_grant", "error_description": "Not a valid token"}, 400)
            return self.answer(pair(token.split("_")[1]))
        if self.path == "/v1/device/authorize":
            return self.answer({"device_code": "sad_dave_1", "user_code": "ABCD-EFGH", "interval": 1, "expires_in": 600})
        if self.path == "/v1/oauth/introspect":
            ASKED.append(self.path)
            claims = claims_of(body["token"])
            who = account(claims["fid"])
            return self.answer({
                "active": True, "sub": who["uuid"], "id": who["id"], "kind": who["kind"], "aud": "starter",
                "client_id": "starter", "token_type": "access_token", "exp": claims["exp"],
            })
        if self.path == "/v1/oauth/revoke":
            return self.answer({})
        if self.path == "/v1/events/ack":
            return self.answer({})
        if self.path == "/v1/proofs/user-verification":
            name = claims_of(body["subject_token"])["fid"]
            return self.answer({
                "kind": "user_verification", "issuing_app": "starter", "receiving_app": "briefcase",
                "user": account(name), "scopes": body["scopes"], "proof_token": "sap_test",
            })
        if self.path == "/api/v1/obo/folders/create":
            return self.answer({"path": f"{body['parent_path']}/{body['name']}".strip("/")})
        if self.path == "/api/v1/obo/link-access":
            return self.answer({"enabled": True, "effective": True})
        operation = body.get("operation_id")
        with LOCK:
            if self.path == "/api/v1/obo/uploads/reserve" and operation not in UPLOADS:
                UPLOADS[operation] = {
                    "operation_id": operation, "upload_id": str(uuid.uuid4()), "state": "reserved",
                    "capability": "made-up", "size": body["size"],
                }
            item = UPLOADS.get(operation)
            if item and self.path == "/api/v1/obo/uploads/commit":
                item.update(state="committed", published_entry_id=str(uuid.uuid4()))
        self.answer(item, 200) if item else self.answer({"error": "not_found"}, 404)


# By default only five connections may wait; the tests open many at once.
ThreadingHTTPServer.request_queue_size = 128
ThreadingHTTPServer(("127.0.0.1", 9100), Neighbour).serve_forever()
