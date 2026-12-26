"""Stands in for Silicon Accounts and Briefcase in the two copies test. It knows no secret and keeps nothing on disk.

Each copy of the server has one beside it on 127.0.0.1, because the server speaks plain HTTP only to its own computer.
"""
import json
import os
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HERE = "http://127.0.0.1:9100"
# What the real Briefcase says today.
CONTRACT = os.environ.get("BRIEFCASE_CONTRACT", "5.5.0")
UPLOADS = {}
LOCK = threading.Lock()
OPERATIONS = [
    ("POST", "/obo/folders/create", "3.0.0"),
    ("POST", "/obo/uploads/reserve", "3.0.0"),
    ("POST", "/obo/uploads/status", "3.0.0"),
    ("POST", "/obo/uploads/commit", "3.0.0"),
    ("POST", "/obo/link-access", "3.0.0"),
    ("PUT", "/obo/uploads/{upload_id}/content", "2.1.0"),
]


def account(name):
    return {"uuid": str(uuid.uuid5(uuid.NAMESPACE_DNS, name)), "kind": "carbon", "id": f"c:{name}"}


def pair(name):
    expiry = int(time.time()) + 3600
    until = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(expiry + 86400))
    return {
        "access_token": f"sat_{name}_{expiry}",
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

    def do_GET(self):
        if self.path == "/.well-known/openid-configuration":
            return self.answer({"authorization_endpoint": f"{HERE}/authorize"})
        if self.path == "/api/version":
            return self.answer({
                "service": "silicon-briefcase", "selected_api_version": "v1", "contract_version": CONTRACT,
                "operations": [{"method": m, "path": p, "version": v} for m, p, v in OPERATIONS],
            })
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
        body = json.loads(self.body() or b"{}")
        if self.path == "/v1/oauth/token":
            # The name of the account is part of the made-up token: slt_alice_anything
            token = body.get("slt") or body.get("code") or body.get("device_code") or body.get("refresh_token") or ""
            if "refused" in token:
                return self.answer({"error": "invalid_grant", "error_description": "Not a valid token"}, 400)
            return self.answer(pair(token.split("_")[1]))
        if self.path == "/v1/device/authorize":
            return self.answer({"device_code": "sad_dave_1", "user_code": "ABCD-EFGH", "interval": 1, "expires_in": 600})
        if self.path == "/v1/oauth/introspect":
            _, name, expiry = body["token"].split("_")
            who = account(name)
            return self.answer({
                "active": True, "sub": who["uuid"], "id": who["id"], "kind": who["kind"], "aud": "starter",
                "client_id": "starter", "token_type": "access_token", "exp": int(expiry),
            })
        if self.path == "/v1/oauth/revoke":
            return self.answer({})
        if self.path == "/v1/proofs/user-verification":
            name = body["subject_token"].split("_")[1]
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
